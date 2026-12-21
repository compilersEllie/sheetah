#![cfg(target_os = "android")]

use parallax::android::jni::objects::{JObject, JString, JValue};
use parallax::android::jni::{JNIEnv, JavaVM};
use sheetah_model::frontend::SheetahError;
use sheetah_model::frontend::{SafDoc, SafOps};
use std::sync::Arc;

#[derive(Debug)]
pub struct AndroidSafBridge;

fn with_env<T>(
    f: impl FnOnce(&mut JNIEnv, &JObject<'_>) -> Result<T, String>,
) -> Result<T, String> {
    let ctx = ndk_context::android_context();
    let vm = unsafe { JavaVM::from_raw(ctx.vm().cast()) }.map_err(|e| e.to_string())?;
    let mut env = vm.attach_current_thread().map_err(|e| e.to_string())?;
    let activity = unsafe { JObject::from_raw(ctx.context().cast()) };
    let res = f(&mut env, &activity);
    // don't detach permanently; attach_current_thread is fine to call repeatedly.
    res
}

fn jstring(env: &mut JNIEnv, s: &str) -> Result<JString<'_>, String> {
    env.new_string(s).map_err(|e| e.to_string())
}

fn get_string(env: &mut JNIEnv, obj: JObject) -> Result<String, String> {
    let s: JString = obj.into();
    let out = env.get_string(&s).map_err(|e| e.to_string())?;
    Ok(out.to_string_lossy().into_owned())
}

fn resolver<'a>(env: &mut JNIEnv<'a>, activity: &JObject<'a>) -> Result<JObject<'a>, String> {
    env.call_method(
        activity,
        "getContentResolver",
        "()Landroid/content/ContentResolver;",
        &[],
    )
    .map_err(|e| e.to_string())?
    .l()
    .map_err(|e| e.to_string())
}

fn is_markdown(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".md")
}

#[async_trait::async_trait]
impl SafOps for AndroidSafBridge {
    async fn list_markdown_docs(
        &self,
        tree_uri: &str,
    ) -> sheetah_model::frontend::Result<Vec<SafDoc>> {
        with_env(|env, activity| {
            let resolver = resolver(env, activity)?;
            let tree = jstring(env, tree_uri)?;
            let tree_uri_obj = env.call_static_method(
                "android/net/Uri",
                "parse",
                "(Ljava/lang/String;)Landroid/net/Uri;",
                &[JValue::Object(&tree)],
            ).map_err(|e| e.to_string())?.l().map_err(|e| e.to_string())?;
            let doc_id = env.call_static_method(
                "android/provider/DocumentsContract",
                "getTreeDocumentId",
                "(Landroid/net/Uri;)Ljava/lang/String;",
                &[JValue::Object(&tree_uri_obj)],
            ).map_err(|e| e.to_string())?.l().map_err(|e| e.to_string())?;
            let children_uri = env.call_static_method(
                "android/provider/DocumentsContract",
                "buildChildDocumentsUriUsingTree",
                "(Landroid/net/Uri;Ljava/lang/String;)Landroid/net/Uri;",
                &[JValue::Object(&tree_uri_obj), JValue::Object(&doc_id)],
            ).map_err(|e| e.to_string())?.l().map_err(|e| e.to_string())?;

            let projection = env.new_object_array(2, "java/lang/String", JObject::null()).map_err(|e| e.to_string())?;
            let col_id = jstring(env, "_id")?; // document_id
            let col_name = jstring(env, "_display_name")?;
            env.set_object_array_element(&projection, 0, col_id).map_err(|e| e.to_string())?;
            env.set_object_array_element(&projection, 1, col_name).map_err(|e| e.to_string())?;

            let cursor = env.call_method(
                &resolver,
                "query",
                "(Landroid/net/Uri;[Ljava/lang/String;Ljava/lang/String;[Ljava/lang/String;Ljava/lang/String;)Landroid/database/Cursor;",
                &[JValue::Object(&children_uri), JValue::Object(&projection), JValue::Object(&JObject::null()), JValue::Object(&JObject::null()), JValue::Object(&JObject::null())],
            ).map_err(|e| e.to_string())?.l().map_err(|e| e.to_string())?;
            if cursor.is_null() { return Ok(vec![]); }
            let mut out = Vec::new();
            loop {
                let has = env.call_method(&cursor, "moveToNext", "()Z", &[]).map_err(|e| e.to_string())?.z().map_err(|e| e.to_string())?;
                if !has { break; }
                let doc_id = env.call_method(&cursor, "getString", "(I)Ljava/lang/String;", &[JValue::Int(0)]).map_err(|e| e.to_string())?.l().map_err(|e| e.to_string())?;
                let name = env.call_method(&cursor, "getString", "(I)Ljava/lang/String;", &[JValue::Int(1)]).map_err(|e| e.to_string())?.l().map_err(|e| e.to_string())?;
                let name = get_string(env, name)?;
                if !is_markdown(&name) { continue; }
                let doc_uri = env.call_static_method(
                    "android/provider/DocumentsContract",
                    "buildDocumentUriUsingTree",
                    "(Landroid/net/Uri;Ljava/lang/String;)Landroid/net/Uri;",
                    &[JValue::Object(&tree_uri_obj), JValue::Object(&doc_id)],
                ).map_err(|e| e.to_string())?.l().map_err(|e| e.to_string())?;
                let uri = env.call_method(&doc_uri, "toString", "()Ljava/lang/String;", &[]).map_err(|e| e.to_string())?.l().map_err(|e| e.to_string())?;
                let uri = get_string(env, uri)?;
                out.push(SafDoc { uri, name });
            }
            let _ = env.call_method(&cursor, "close", "()V", &[]);
            Ok(out)
        }).map_err(SheetahError::NoteStoreError)
    }

    async fn read_doc(&self, doc_uri: &str) -> sheetah_model::frontend::Result<String> {
        with_env(|env, activity| {
            let resolver = resolver(env, activity)?;
            let uri_s = jstring(env, doc_uri)?;
            let uri = env
                .call_static_method(
                    "android/net/Uri",
                    "parse",
                    "(Ljava/lang/String;)Landroid/net/Uri;",
                    &[JValue::Object(&uri_s)],
                )
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            let stream = env
                .call_method(
                    &resolver,
                    "openInputStream",
                    "(Landroid/net/Uri;)Ljava/io/InputStream;",
                    &[JValue::Object(&uri)],
                )
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            let baos = env
                .new_object("java/io/ByteArrayOutputStream", "()V", &[])
                .map_err(|e| e.to_string())?;
            let buf = env.new_byte_array(4096).map_err(|e| e.to_string())?;
            loop {
                let n = env
                    .call_method(&stream, "read", "([B)I", &[JValue::Object(&buf)])
                    .map_err(|e| e.to_string())?
                    .i()
                    .map_err(|e| e.to_string())?;
                if n <= 0 {
                    break;
                }
                env.call_method(
                    &baos,
                    "write",
                    "([BII)V",
                    &[JValue::Object(&buf), JValue::Int(0), JValue::Int(n)],
                )
                .map_err(|e| e.to_string())?;
            }
            let _ = env.call_method(&stream, "close", "()V", &[]);
            let bytes = env
                .call_method(&baos, "toByteArray", "()[B", &[])
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            let bytes = env
                .convert_byte_array(bytes.into())
                .map_err(|e| e.to_string())?;
            String::from_utf8(bytes).map_err(|e| e.to_string())
        })
        .map_err(SheetahError::NoteStoreError)
    }

    async fn write_doc(&self, doc_uri: &str, content: &str) -> sheetah_model::frontend::Result<()> {
        with_env(|env, activity| {
            let resolver = resolver(env, activity)?;
            let uri_s = jstring(env, doc_uri)?;
            let mode = jstring(env, "wt")?;
            let uri = env
                .call_static_method(
                    "android/net/Uri",
                    "parse",
                    "(Ljava/lang/String;)Landroid/net/Uri;",
                    &[JValue::Object(&uri_s)],
                )
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            let stream = env
                .call_method(
                    &resolver,
                    "openOutputStream",
                    "(Landroid/net/Uri;Ljava/lang/String;)Ljava/io/OutputStream;",
                    &[JValue::Object(&uri), JValue::Object(&mode)],
                )
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            let bytes = env
                .byte_array_from_slice(content.as_bytes())
                .map_err(|e| e.to_string())?;
            env.call_method(&stream, "write", "([B)V", &[JValue::Object(&bytes)])
                .map_err(|e| e.to_string())?;
            let _ = env.call_method(&stream, "flush", "()V", &[]);
            let _ = env.call_method(&stream, "close", "()V", &[]);
            Ok(())
        })
        .map_err(SheetahError::NoteStoreError)
    }

    async fn create_doc(
        &self,
        tree_uri: &str,
        display_name: &str,
        content: &str,
    ) -> sheetah_model::frontend::Result<SafDoc> {
        with_env(|env, activity| {
            let resolver = resolver(env, activity)?;
            let tree = jstring(env, tree_uri)?;
            let tree_uri_obj = env.call_static_method("android/net/Uri", "parse", "(Ljava/lang/String;)Landroid/net/Uri;", &[JValue::Object(&tree)]).map_err(|e| e.to_string())?.l().map_err(|e| e.to_string())?;
            let doc_id = env.call_static_method("android/provider/DocumentsContract", "getTreeDocumentId", "(Landroid/net/Uri;)Ljava/lang/String;", &[JValue::Object(&tree_uri_obj)]).map_err(|e| e.to_string())?.l().map_err(|e| e.to_string())?;
            let parent = env.call_static_method("android/provider/DocumentsContract", "buildDocumentUriUsingTree", "(Landroid/net/Uri;Ljava/lang/String;)Landroid/net/Uri;", &[JValue::Object(&tree_uri_obj), JValue::Object(&doc_id)]).map_err(|e| e.to_string())?.l().map_err(|e| e.to_string())?;
            let mime = jstring(env, "text/markdown")?;
            let name = jstring(env, display_name)?;
            let new_uri = env.call_static_method("android/provider/DocumentsContract", "createDocument", "(Landroid/content/ContentResolver;Landroid/net/Uri;Ljava/lang/String;Ljava/lang/String;)Landroid/net/Uri;", &[JValue::Object(&resolver), JValue::Object(&parent), JValue::Object(&mime), JValue::Object(&name)]).map_err(|e| e.to_string())?.l().map_err(|e| e.to_string())?;
            let uri = env.call_method(&new_uri, "toString", "()Ljava/lang/String;", &[]).map_err(|e| e.to_string())?.l().map_err(|e| e.to_string())?;
            let uri = get_string(env, uri)?;
            drop(new_uri);
            // write content
            let uri_s = jstring(env, &uri)?;
            let mode = jstring(env, "wt")?;
            let uri_obj = env.call_static_method("android/net/Uri", "parse", "(Ljava/lang/String;)Landroid/net/Uri;", &[JValue::Object(&uri_s)]).map_err(|e| e.to_string())?.l().map_err(|e| e.to_string())?;
            let stream = env.call_method(&resolver, "openOutputStream", "(Landroid/net/Uri;Ljava/lang/String;)Ljava/io/OutputStream;", &[JValue::Object(&uri_obj), JValue::Object(&mode)]).map_err(|e| e.to_string())?.l().map_err(|e| e.to_string())?;
            let bytes = env.byte_array_from_slice(content.as_bytes()).map_err(|e| e.to_string())?;
            env.call_method(&stream, "write", "([B)V", &[JValue::Object(&bytes)]).map_err(|e| e.to_string())?;
            let _ = env.call_method(&stream, "close", "()V", &[]);
            Ok(SafDoc { uri, name: display_name.to_string() })
        }).map_err(SheetahError::NoteStoreError)
    }

    async fn remove_doc(&self, doc_uri: &str) -> sheetah_model::frontend::Result<()> {
        with_env(|env, activity| {
            let resolver = resolver(env, activity)?;
            let uri_s = jstring(env, doc_uri)?;
            let uri = env
                .call_static_method(
                    "android/net/Uri",
                    "parse",
                    "(Ljava/lang/String;)Landroid/net/Uri;",
                    &[JValue::Object(&uri_s)],
                )
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            env.call_static_method(
                "android/provider/DocumentsContract",
                "deleteDocument",
                "(Landroid/content/ContentResolver;Landroid/net/Uri;)Z",
                &[JValue::Object(&resolver), JValue::Object(&uri)],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
        .map_err(SheetahError::NoteStoreError)
    }

    async fn rename_doc(
        &self,
        doc_uri: &str,
        new_display_name: &str,
    ) -> sheetah_model::frontend::Result<SafDoc> {
        with_env(|env, activity| {
            let resolver = resolver(env, activity)?;
            let uri_s = jstring(env, doc_uri)?;
            let uri = env.call_static_method("android/net/Uri", "parse", "(Ljava/lang/String;)Landroid/net/Uri;", &[JValue::Object(&uri_s)]).map_err(|e| e.to_string())?.l().map_err(|e| e.to_string())?;
            let name = jstring(env, new_display_name)?;
            let new_uri = env.call_static_method("android/provider/DocumentsContract", "renameDocument", "(Landroid/content/ContentResolver;Landroid/net/Uri;Ljava/lang/String;)Landroid/net/Uri;", &[JValue::Object(&resolver), JValue::Object(&uri), JValue::Object(&name)]).map_err(|e| e.to_string())?.l().map_err(|e| e.to_string())?;
            let (uri, final_name) = if new_uri.is_null() {
                (doc_uri.to_string(), new_display_name.to_string())
            } else {
                let uri = env.call_method(&new_uri, "toString", "()Ljava/lang/String;", &[]).map_err(|e| e.to_string())?.l().map_err(|e| e.to_string())?;
                (get_string(env, uri)?, new_display_name.to_string())
            };
            Ok(SafDoc { uri, name: final_name })
        }).map_err(SheetahError::NoteStoreError)
    }

    async fn persist_tree_permission(&self, tree_uri: &str) -> sheetah_model::frontend::Result<()> {
        with_env(|env, activity| {
            let resolver = resolver(env, activity)?;
            let uri_s = jstring(env, tree_uri)?;
            let uri = env
                .call_static_method(
                    "android/net/Uri",
                    "parse",
                    "(Ljava/lang/String;)Landroid/net/Uri;",
                    &[JValue::Object(&uri_s)],
                )
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            let flags = 3i32; // FLAG_GRANT_READ_URI_PERMISSION | FLAG_GRANT_WRITE_URI_PERMISSION
            let _ = env.call_method(
                &resolver,
                "takePersistableUriPermission",
                "(Landroid/net/Uri;I)V",
                &[JValue::Object(&uri), JValue::Int(flags)],
            );
            Ok(())
        })
        .map_err(SheetahError::NoteStoreError)
    }
}

use std::sync::{Mutex, OnceLock};

fn picked_tree_uri_slot() -> &'static Mutex<Option<String>> {
    static SLOT: OnceLock<Mutex<Option<String>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

/// Store a tree URI returned by the Android document picker.
pub fn set_picked_tree_uri(uri: String) {
    if let Ok(mut slot) = picked_tree_uri_slot().lock() {
        *slot = Some(uri);
    }
}

/// Take a pending tree URI returned by the Android document picker, if any.
pub fn take_picked_tree_uri() -> Option<String> {
    picked_tree_uri_slot()
        .lock()
        .ok()
        .and_then(|mut slot| slot.take())
}

/// JNI callback hook: the Android runtime/activity result bridge can call this
/// when ACTION_OPEN_DOCUMENT_TREE returns a tree URI. This is in-repo plumbing;
/// a runtime that does not call it leaves the manual-paste prompt as fallback.
#[no_mangle]
pub extern "system" fn Java_sheetah_parallax_SafResult_onTreeUri(
    mut env: JNIEnv,
    _class: JObject,
    uri: JString,
) {
    if let Ok(uri) = env.get_string(&uri) {
        let uri = uri.to_string_lossy().into_owned();
        if !uri.is_empty() {
            set_picked_tree_uri(uri);
        }
    }
}

/// Best-effort launch of ACTION_OPEN_DOCUMENT_TREE so the user can pick a vault.
/// If the runtime delivers the result via [`Java_sheetah_parallax_SafResult_onTreeUri`],
/// the UI polls and consumes it; otherwise the user may paste the URI into the prompt.
pub fn launch_open_document_tree() -> Result<(), String> {
    with_env(|env, activity| {
        let action = jstring(env, "android.intent.action.OPEN_DOCUMENT_TREE")?;
        let intent = env
            .new_object(
                "android/content/Intent",
                "(Ljava/lang/String;)V",
                &[JValue::Object(&action)],
            )
            .map_err(|e| e.to_string())?;
        let flags = 1 | 2 | 64 | 128; // READ|WRITE|PERSISTABLE|PREFIX
        env.call_method(
            &intent,
            "addFlags",
            "(I)Landroid/content/Intent;",
            &[JValue::Int(flags)],
        )
        .map_err(|e| e.to_string())?;
        env.call_method(
            activity,
            "startActivity",
            "(Landroid/content/Intent;)V",
            &[JValue::Object(&intent)],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    })
}

pub fn take_persistable_tree_permission(tree_uri: &str) -> Result<(), String> {
    with_env(|env, activity| {
        let resolver = resolver(env, activity)?;
        let uri_s = jstring(env, tree_uri)?;
        let uri = env
            .call_static_method(
                "android/net/Uri",
                "parse",
                "(Ljava/lang/String;)Landroid/net/Uri;",
                &[JValue::Object(&uri_s)],
            )
            .map_err(|e| e.to_string())?
            .l()
            .map_err(|e| e.to_string())?;
        let flags = 3i32;
        let _ = env.call_method(
            &resolver,
            "takePersistableUriPermission",
            "(Landroid/net/Uri;I)V",
            &[JValue::Object(&uri), JValue::Int(flags)],
        );
        Ok(())
    })
}

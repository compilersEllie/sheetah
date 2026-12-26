#![cfg(target_os = "android")]

use log;
use parallax::android::jni::objects::{JObject, JString, JValue};
use parallax::android::jni::{JNIEnv, JavaVM};
use sheetah_model::error::SheetahError;
use sheetah_model::frontend::{SafDoc, SafOps};

#[derive(Debug)]
pub struct AndroidSafBridge;

unsafe extern "C" {
    fn dlopen(filename: *const std::ffi::c_char, flags: i32) -> *mut std::ffi::c_void;
    fn dlsym(
        handle: *mut std::ffi::c_void,
        symbol: *const std::ffi::c_char,
    ) -> *mut std::ffi::c_void;
}

const RTLD_NOW: i32 = 2;

fn with_env<T>(
    f: impl for<'local> FnOnce(&mut JNIEnv<'local>, &JObject<'local>) -> Result<T, String>,
) -> Result<T, String> {
    type GetCreated = unsafe extern "system" fn(
        *mut *mut parallax::android::jni::sys::JavaVM,
        parallax::android::jni::sys::jsize,
        *mut parallax::android::jni::sys::jsize,
    ) -> parallax::android::jni::sys::jint;
    let mut sym = unsafe { dlsym(std::ptr::null_mut(), c"JNI_GetCreatedJavaVMs".as_ptr()) };
    if sym.is_null() {
        for lib in [c"libnativehelper.so".as_ptr(), c"libart.so".as_ptr()] {
            let handle = unsafe { dlopen(lib, RTLD_NOW) };
            if !handle.is_null() {
                sym = unsafe { dlsym(handle, c"JNI_GetCreatedJavaVMs".as_ptr()) };
                if !sym.is_null() {
                    break;
                }
            }
        }
    }
    if sym.is_null() {
        return Err("JNI_GetCreatedJavaVMs not found".to_string());
    }
    let get_created: GetCreated = unsafe { std::mem::transmute(sym) };
    let mut vm_buf = [std::ptr::null_mut()];
    let mut count = 0;
    let status = unsafe { get_created(vm_buf.as_mut_ptr(), 1, &mut count) };
    if status != 0 || count == 0 {
        return Err("no JavaVM available".to_string());
    }
    let vm = unsafe { JavaVM::from_raw(vm_buf[0]) }.map_err(|e| e.to_string())?;
    let mut env = vm.attach_current_thread().map_err(|e| e.to_string())?;
    let activity_thread = env
        .find_class("android/app/ActivityThread")
        .map_err(|e| e.to_string())?;
    let app = env
        .call_static_method(
            activity_thread,
            "currentApplication",
            "()Landroid/app/Application;",
            &[],
        )
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;
    f(&mut env, &app)
}

fn jstring<'local>(env: &mut JNIEnv<'local>, s: &str) -> Result<JString<'local>, String> {
    env.new_string(s).map_err(|e| e.to_string())
}

fn get_string(env: &mut JNIEnv<'_>, obj: JObject<'_>) -> Result<String, String> {
    let s: JString = obj.into();
    let out = env.get_string(&s).map_err(|e| e.to_string())?;
    Ok(out.to_string_lossy().into_owned())
}

fn resolver<'local>(
    env: &mut JNIEnv<'local>,
    activity: &JObject<'local>,
) -> Result<JObject<'local>, String> {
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
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".md") || lower.ends_with(".markdown")
}

#[async_trait::async_trait]
impl SafOps for AndroidSafBridge {
    async fn list_markdown_docs(&self, tree_uri: &str) -> Result<Vec<SafDoc>, SheetahError> {
        with_env(|env, activity| {
            let resolver = resolver(env, activity)?;
            let tree = jstring(env, tree_uri)?;
            let tree_uri_obj = env
                .call_static_method(
                    "android/net/Uri",
                    "parse",
                    "(Ljava/lang/String;)Landroid/net/Uri;",
                    &[JValue::Object(&tree)],
                )
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            let root_doc_id = env
                .call_static_method(
                    "android/provider/DocumentsContract",
                    "getTreeDocumentId",
                    "(Landroid/net/Uri;)Ljava/lang/String;",
                    &[JValue::Object(&tree_uri_obj)],
                )
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            let root_doc_id = get_string(env, root_doc_id)?;

            let projection = env
                .new_object_array(5, "java/lang/String", JObject::null())
                .map_err(|e| e.to_string())?;
            let col_id = jstring(env, "document_id")?;
            let col_name = jstring(env, "_display_name")?;
            let col_mime = jstring(env, "mime_type")?;
            let col_last = jstring(env, "last_modified")?;
            let col_size = jstring(env, "_size")?;
            env.set_object_array_element(&projection, 0, col_id)
                .map_err(|e| e.to_string())?;
            env.set_object_array_element(&projection, 1, col_name)
                .map_err(|e| e.to_string())?;
            env.set_object_array_element(&projection, 2, col_mime)
                .map_err(|e| e.to_string())?;
            env.set_object_array_element(&projection, 3, col_last)
                .map_err(|e| e.to_string())?;
            env.set_object_array_element(&projection, 4, col_size)
                .map_err(|e| e.to_string())?;

            let mut out = Vec::new();
            let mut pending: Vec<(String, String)> = vec![(root_doc_id, String::new())];
            while let Some((doc_id, prefix)) = pending.pop() {
                let doc_id_j = jstring(env, &doc_id)?;
                let children_uri = env
                    .call_static_method(
                        "android/provider/DocumentsContract",
                        "buildChildDocumentsUriUsingTree",
                        "(Landroid/net/Uri;Ljava/lang/String;)Landroid/net/Uri;",
                        &[JValue::Object(&tree_uri_obj), JValue::Object(&doc_id_j)],
                    )
                    .map_err(|e| e.to_string())?
                    .l()
                    .map_err(|e| e.to_string())?;

                let cursor = env
                    .call_method(
                        &resolver,
                        "query",
                        "(Landroid/net/Uri;[Ljava/lang/String;Ljava/lang/String;[Ljava/lang/String;Ljava/lang/String;)Landroid/database/Cursor;",
                        &[
                            JValue::Object(&children_uri),
                            JValue::Object(&projection),
                            JValue::Object(&JObject::null()),
                            JValue::Object(&JObject::null()),
                            JValue::Object(&JObject::null()),
                        ],
                    )
                    .map_err(|e| e.to_string())?
                    .l()
                    .map_err(|e| e.to_string())?;
                if cursor.is_null() {
                    continue;
                }
                loop {
                    let has = env
                        .call_method(&cursor, "moveToNext", "()Z", &[])
                        .map_err(|e| e.to_string())?
                        .z()
                        .map_err(|e| e.to_string())?;
                    if !has {
                        break;
                    }
                    let child_id = env
                        .call_method(&cursor, "getString", "(I)Ljava/lang/String;", &[JValue::Int(0)])
                        .map_err(|e| e.to_string())?
                        .l()
                        .map_err(|e| e.to_string())?;
                    let name = env
                        .call_method(&cursor, "getString", "(I)Ljava/lang/String;", &[JValue::Int(1)])
                        .map_err(|e| e.to_string())?
                        .l()
                        .map_err(|e| e.to_string())?;
                    let mime = env
                        .call_method(&cursor, "getString", "(I)Ljava/lang/String;", &[JValue::Int(2)])
                        .map_err(|e| e.to_string())?
                        .l()
                        .map_err(|e| e.to_string())?;
                    let child_id = get_string(env, child_id)?;
                    let name = get_string(env, name)?;
                    let mime = get_string(env, mime)?;
                    let last_modified = env
                        .call_method(&cursor, "getLong", "(I)J", &[JValue::Int(3)])
                        .ok()
                        .and_then(|v| v.j().ok());
                    let size = env
                        .call_method(&cursor, "getLong", "(I)J", &[JValue::Int(4)])
                        .ok()
                        .and_then(|v| v.j().ok());
                    let rel_path = format!("{prefix}{name}");
                    if mime == "vnd.android.document/directory" {
                        if out.len() < 5 { log::info!("sheetah: SAF dir sample name={} id={}", rel_path, child_id); }
                        pending.push((child_id, format!("{rel_path}/")));
                        continue;
                    }
                    if !is_markdown(&name) {
                        continue;
                    }
                    let child_id_j = jstring(env, &child_id)?;
                    let doc_uri = env
                        .call_static_method(
                            "android/provider/DocumentsContract",
                            "buildDocumentUriUsingTree",
                            "(Landroid/net/Uri;Ljava/lang/String;)Landroid/net/Uri;",
                            &[JValue::Object(&tree_uri_obj), JValue::Object(&child_id_j)],
                        )
                        .map_err(|e| e.to_string())?
                        .l()
                        .map_err(|e| e.to_string())?;
                    let uri = env
                        .call_method(&doc_uri, "toString", "()Ljava/lang/String;", &[])
                        .map_err(|e| e.to_string())?
                        .l()
                        .map_err(|e| e.to_string())?;
                    let uri = get_string(env, uri)?;
                    if out.len() < 5 {
                        log::info!("sheetah: SAF doc sample name={} uri={}", rel_path, uri);
                    }
                    out.push(SafDoc {
                        uri,
                        name,
                        path: rel_path,
                        last_modified_ms: last_modified,
                        size,
                    });
                }
                let _ = env.call_method(&cursor, "close", "()V", &[]);
            }
            out.sort_by(|a, b| a.name.cmp(&b.name).then(a.uri.cmp(&b.uri)));
            log::info!("sheetah: SAF listed {} markdown docs from tree", out.len());
            Ok(out)
        })
        .map_err(|e| {
            log::warn!("sheetah: SAF list_markdown_docs failed: {e}");
            SheetahError::NoteStoreError(e)
        })
    }

    async fn read_doc(&self, doc_uri: &str) -> Result<String, SheetahError> {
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
            let bytes: parallax::android::jni::objects::JByteArray = bytes.into();
            let bytes = env.convert_byte_array(bytes).map_err(|e| e.to_string())?;
            String::from_utf8(bytes).map_err(|e| e.to_string())
        })
        .map_err(SheetahError::NoteStoreError)
    }

    async fn write_doc(&self, doc_uri: &str, content: &str) -> Result<(), SheetahError> {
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
    ) -> Result<SafDoc, SheetahError> {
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
            Ok(SafDoc {
                uri,
                name: display_name.to_string(),
                path: display_name.to_string(),
                last_modified_ms: None,
                size: None,
            })
        }).map_err(SheetahError::NoteStoreError)
    }

    async fn remove_doc(&self, doc_uri: &str) -> Result<(), SheetahError> {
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
    ) -> Result<SafDoc, SheetahError> {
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
            Ok(SafDoc {
                uri,
                name: final_name.clone(),
                path: final_name,
                last_modified_ms: None,
                size: None,
            })
        }).map_err(SheetahError::NoteStoreError)
    }
}

/// Best-effort launch of ACTION_OPEN_DOCUMENT_TREE so the user can pick a vault.
/// The selected URI cannot be captured in-app yet (no onActivityResult hook), so
/// the user may need to paste the URI into the vault prompt.
/// Launch ACTION_OPEN_DOCUMENT_TREE via the Parallax runtime so the result is
/// delivered through the runtime's activity-result dispatch.
pub fn launch_open_document_tree(window: &parallax::gpui::Window) -> Result<(), String> {
    parallax_android::start_open_document_tree(window).map_err(|e| e.to_string())
}

/// Take a pending tree URI returned by the Android document picker, if any.
pub fn take_picked_tree_uri() -> Option<String> {
    parallax_android::take_picked_tree_uri()
}

pub fn take_persistable_tree_permission(_tree_uri: &str) -> Result<(), String> {
    // Persistable permission is taken by the Parallax runtime file picker.
    // Avoid ndk_context here: it is not initialized in this runtime.
    Ok(())
}

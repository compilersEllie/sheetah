# Android launcher + store metadata (sheetah-parallax)

Cargo-parallax rewrites its generated Android project (including
`AndroidManifest.xml`) on every run, so repo-maintained extras are applied
by a wrapper + patch step instead of editing generated files.

## Build

```bash
scripts/build-android-parallax.sh            # debug
scripts/build-android-parallax.sh --release  # release (rebuilds gradle debug
```
Currently `assembleDebug` after patching; `--release` passes through to
cargo-parallax's first build but the patched rebuild targets `assembleDebug`
- adjust `build-android-parallax.sh` for release output when signing is
added.

It runs `cargo parallax build android`, then
`scripts/patch_android_metadata.py` on the generated project
(`$CARGO_TARGET_DIR|cargo-target/parallax/android/sheetah-parallax`),
then `gradle assembleDebug`. Set `GRADLE_BIN`, or it finds `gradle` /
`gradlew` / `$GEN/gradlew` / a Gradle wrapper dist.

## Source of truth

`sheetah-parallax/parallax.toml` (cargo-parallax `[app]` + `[android]`):
- `app.name` - launcher label (`Sheetah`)
- `app.id` - `dev.sheetah.parallax` (applicationId + namespace + bundle id)
- `app.icon` - source SVG `../packaging/icons/sheetah.svg`
- `app.version` - Android `versionName` (unset -> Cargo package version,
  currently `0.1.1-pre-alpha`)
- `android.version_code` - `versionCode` (1); monotonic per release; can't
  decrease; unset -> semver build number else 1
- `android.min_sdk`, `android.target_sdk`, `android.abis`
- `[android.release].keystore`, `key_alias` (no secrets in repo;
  `PARALLAX_KEY_PASSWORD`, `PARALLAX_KEYSTORE_PASSWORD` in env)

`sheetah-parallax/android-metadata.json` (this repo, patched in):
- `application_attributes`: `roundIcon`, `appCategory`, `description`,
  `allowBackup`, `usesCleartextTraffic`, `resizeableActivity`, ...
- `activity_attributes`, `screen_orientation` (`fullUser`)
- `permissions`: `name`, optional `maxSdkVersion`; currently `INTERNET`,
  `POST_NOTIFICATIONS`, `READ_EXTERNAL_STORAGE` (maxSdkVersion 32),
  `READ_MEDIA_IMAGES`, `READ_MEDIA_VIDEO`, `READ_MEDIA_AUDIO`,
  `READ_MEDIA_VISUAL_USER_SELECTED`
- `strings`: `app_description`, ...
- `store_listing`: `name`, `short_description`, `long_description`,
  `category`, `website`, `privacy_policy`, ... written to
  `store-listing/` in generated project; **not** pushed to Play Console
  (needs `gradle-play-publisher` / Play Developer API / manual upload).

## Icons

Source: `packaging/icons/sheetah.svg`. Requirements for launcher icons:
square SVG; safe area 72/108; solid background from SVG top-left pixel;
adaptive `<background>` + `<foreground>`; cargo-parallax renders legacy
`ic_launcher*.png`, `ic_launcher_foreground`, `ic_launcher_background`.
Our patcher adds:
- `android:roundIcon="@mipmap/ic_launcher_round"` + generated round PNGs
- adaptive `<monochrome android:drawable="@mipmap/ic_launcher_monochrome">`
  + generated single-colour PNGs
No `monochrome` variant ships inside cargo-parallax; we render it from
`ic_launcher_foreground` per density.

## Other launcher metadata

- `screenOrientation`, `resizeableActivity`, `appCategory`, `description`,
  `roundIcon`, `monochrome`, `allowBackup`, `usesCleartextTraffic`, sdk +
  abis + version fields above.
- App `label` localization (`@string`, `res/values-xx`) - not wired.
- `CATEGORY_*` beyond LAUNCHER; `screenLayout`, `locale`, `density`,
  `layoutDirection`, `fontScale`, etc.
- Play Store listing short/long description, screenshots, feature graphic,
  data-safety, ratings, tracks - store-side, shipped `store-listing/`
  text but no publisher.

## File launching (not implemented)

No `VIEW` / `SEND` / `EDIT` intent-filters, `CATEGORY_DEFAULT`, MIME
types, `scheme`, `pathPattern`, `FileProvider`, `onNewIntent`, `ACTION_*`
handling. Candidates to evaluate once persistence + file-open commands
exist:
- **View/edit Markdown**: `.md`, `.markdown`, `text/markdown`,
  `text/x-markdown`, `text/plain`.
- **View/edit tables**: `.csv`, `.tsv`, `text/csv`; **Excel**: `.xlsx`,
  `.xls`, `.ods`, `application/vnd.openxmlformats-officedocument.spreadsheetml.sheet`,
  `application/vnd.ms-excel`, `application/vnd.oasis.opendocument.spreadsheet`;
  **CSV + other imports**; **OpenSheets/workbook** variants; **other
  spreadsheets**.
- **Database / backend import**: SQLite `.sqlite`, `.db`, `.sqlite3`,
  `application/vnd.sqlite3`, `application/x-sqlite3`; `.sheetah` or
  `.sheet` **new workspace** files (open a workspace, not import); which
  extension + magic.
- **Attachments**: `ACTION_SEND`, `ACTION_SEND_MULTIPLE`, `image/*`,
  `audio/*`, `video/*`, `application/pdf`, `*/*`; attach to a note or
  import into a table/cell; copy vs stream; read vs edit; COPY vs
  `FLAG_GRANT_READ_URI_PERMISSION`, `READ_MEDIA_*` runtime grants.

**Applying metadata-only intent-filters would make Sheetah appear in Open
With without reading or editing the file;** code + persistence +
intent routing are required.

## Play Store floor

`minSdk`, `targetSdk`, `compileSdk`, `abis`, `versionCode`, `versionName`,
signing, icons, `appCategory`, `description`, `screenOrientation`,
`resizeableActivity`, permissions, privacy, data safety, listing.
Currently `minSdk=28`, `targetSdk=compileSdk=35`, `versionCode=1`,
`versionName=0.1.1-pre-alpha`; match your actual Play Console floor +
ABI distribution (arm64-v8a release; +x86_64 for emulator tests).
**Unverified against a live Play Console / store policy.**

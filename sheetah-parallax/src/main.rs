fn main() -> Result<(), parallax::Error> {
    #[cfg(not(target_os = "android"))]
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    parallax::run(|cx| {
        sheetah_parallax::launch(cx);
        sheetah_parallax::open_window(cx);
    })
}

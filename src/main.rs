mod annot;
mod app;
mod autostart;
mod canvas;
mod closed;
mod config;
mod export;
mod fx;
mod geom;
mod hotkey;
mod kv;
mod lang;
mod layers;
mod log;
mod overlay;
mod panel;
mod pin;
mod plugin;
mod plugin_list;
mod screen;
mod selftest;
mod session;
mod settings;
mod snap;
mod superkey;
mod toast;
mod toolbar;

fn main() {
    log::init();
    // For messages shown before the configuration has been read.
    lang::apply(lang::Language::Auto);
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--selftest") {
        selftest::run(args.get(1).map_or(".", String::as_str));
    } else {
        app::run();
    }
}

//! Embeds the icon and version info Windows shows for the exe: gpui takes the
//! window and taskbar icon from it too.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=resources/icon.ico");
        winresource::WindowsResource::new().set_icon("resources/icon.ico").compile().expect("embed Windows resources");
    }
}

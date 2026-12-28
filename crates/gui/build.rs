//! Puts the icon and the name of the program into its file, where Windows reads them.

use std::env;
use std::error::Error;

use winresource::WindowsResource;

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=assets/desilt.ico");
    if env::var("CARGO_CFG_TARGET_OS")? == "windows" {
        let mut resource = WindowsResource::new();
        resource.set_icon("assets/desilt.ico");
        resource.set("FileDescription", "Desilt");
        resource.set("ProductName", "Desilt");
        resource.compile_for("desilt")?;
    }
    Ok(())
}

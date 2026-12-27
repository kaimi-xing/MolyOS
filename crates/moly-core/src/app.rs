//! Extensible Rust application registry for Moly OS.
//!
//! Pure Rust IoT applications in `moly-app` register themselves here at boot so
//! they can be launched dynamically from the Moly Shell (`run <app> [args...]`)
//! or auto-started without coupling `moly-core` to any specific application.

use alloc::vec::Vec;

use crate::sync::IrqSpinLock;

pub struct AppDescriptor {
    pub name: &'static str,
    pub usage: &'static str,
    pub description: &'static str,
    pub launch: fn(args: &[&str]) -> Result<usize, &'static str>,
}

static APPS: IrqSpinLock<Vec<&'static AppDescriptor>> = IrqSpinLock::new(Vec::new());

pub fn register(app: &'static AppDescriptor) {
    let mut list = APPS.lock();
    if !list.iter().any(|a| a.name == app.name) {
        list.push(app);
    }
}

pub fn list() -> Vec<&'static AppDescriptor> {
    APPS.lock().clone()
}

pub fn launch(name: &str, args: &[&str]) -> Result<usize, &'static str> {
    let app = {
        let list = APPS.lock();
        list.iter().copied().find(|a| a.name == name)
    };
    match app {
        Some(desc) => (desc.launch)(args),
        None => Err("app not found (type 'apps' to list available Rust apps)"),
    }
}

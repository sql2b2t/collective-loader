//! Hyprland integration: float and size the launcher window.

use super::*;

pub(super) fn request_hyprland_floating(height: u32) {
    if !cfg!(target_os = "linux") {
        return;
    }
    if std::env::var("HYPRLAND_INSTANCE_SIGNATURE")
        .map(|s| s.is_empty())
        .unwrap_or(true)
    {
        return;
    }
    let pid = std::process::id();
    std::thread::spawn(move || {
        for _ in 0..30 {
            let Ok(output) = std::process::Command::new("hyprctl")
                .args(["-j", "clients"])
                .output()
            else {
                return;
            };
            if !output.status.success() {
                return;
            }
            if let Ok(clients) = serde_json::from_slice::<serde_json::Value>(&output.stdout) {
                if let Some(arr) = clients.as_array() {
                    if let Some(found) = arr.iter().find(|c| {
                        c["pid"].as_u64() == Some(pid as u64)
                            && c["title"].as_str() == Some(APP_TITLE)
                    }) {
                        if let Some(addr) = found["address"].as_str() {
                            if addr.starts_with("0x") {
                                let sel = format!("address:{addr}");
                                let dispatch = |args: &[&str]| -> bool {
                                    let Ok(out) = std::process::Command::new("hyprctl")
                                        .arg("dispatch")
                                        .args(args)
                                        .output()
                                    else {
                                        return false;
                                    };
                                    out.status.success()
                                        && String::from_utf8_lossy(&out.stdout).trim() == "ok"
                                };
                                let lua_float =
                                    format!("hl.dsp.window.float({{window='{sel}',action='set'}})");
                                if dispatch(&[&lua_float]) {
                                    let lua_resize = format!(
                                        "hl.dsp.window.resize({{window='{sel}',x=1010,y={height}}})"
                                    );
                                    let lua_center =
                                        format!("hl.dsp.window.center({{window='{sel}'}})");
                                    let _ = dispatch(&[&lua_resize]);
                                    let _ = dispatch(&[&lua_center]);
                                } else {
                                    let _ = dispatch(&["setfloating", &sel]);
                                    let _ = dispatch(&[
                                        "resizewindowpixel",
                                        &format!("exact 1010 {height},{sel}"),
                                    ]);
                                    let _ = dispatch(&["setprop", &sel, "rounding", "24"]);
                                }
                                return;
                            }
                        }
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
}

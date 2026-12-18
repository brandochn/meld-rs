/// Build script: compiles GSettings schemas, GResources, and gettext catalogs
/// for the `gui` feature.
///
/// 1. Copies GSettings schema XML to `target/share/glib-2.0/schemas/`
///    and runs `glib-compile-schemas` if available.
/// 2. Compiles the missing RelaxNG schema into a GResource so that
///    GtkSourceView can load language-spec `.lang` files on Windows/MSYS2
///    (where the bundled `language-specs.gresource` is missing `language2.rng`).
/// 3. Compiles the application icon into a GResource so it can be registered
///    with the GTK icon theme at startup.
/// 4. Compiles the vendored gettext catalogs (`po/*.po`) with `msgfmt` into
///    `target/share/locale/<lang>/LC_MESSAGES/meld-rs.mo` so the runtime can
///    load them.  If `msgfmt` is unavailable the UI gracefully falls back to
///    English and a warning is emitted.
/// 5. Generates the localized desktop entry from
///    `resources/org.gnome.meld-rs.desktop.in` into
///    `target/share/applications/` with `msgfmt --desktop`, falling back to
///    the English template when `msgfmt` is unavailable.
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo::rustc-check-cfg=cfg(gresource_available)");
    println!("cargo::rustc-check-cfg=cfg(icons_available)");
    println!("cargo:rerun-if-changed=po");
    println!("cargo:rerun-if-changed=resources/icons");
    println!("cargo:rerun-if-changed=resources/org.gnome.meld-rs.desktop.in");

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap_or_default());

    compile_schemas(&out_dir);
    compile_gresource(&out_dir);
    compile_icons(&out_dir);
    compile_translations(&out_dir);
    compile_desktop_entry(&out_dir);
    compile_windows_resources();
}

/// Embed the application icon and version metadata into the Windows executable.
///
/// The numeric version is derived from `CARGO_PKG_VERSION` and passed to the
/// resource compiler as macros so the `.rc` template never duplicates the
/// version string.
#[cfg(windows)]
fn compile_windows_resources() {
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let numeric = version.split(['-', '+']).next().unwrap_or("");
    let mut parts = numeric.split('.').map(|p| p.parse::<u16>().unwrap_or(0));
    let major = parts.next().unwrap_or(0);
    let minor = parts.next().unwrap_or(0);
    let patch = parts.next().unwrap_or(0);
    let version_string = format!("{major}.{minor}.{patch}.0");
    let macros = vec![
        format!("VERSION_MAJOR={major}"),
        format!("VERSION_MINOR={minor}"),
        format!("VERSION_PATCH={patch}"),
        format!("VERSION_STRING=\"{version_string}\""),
    ];

    println!("cargo:rerun-if-changed=resources/icons/meld-rs.ico");
    println!("cargo:rerun-if-changed=resources/windows/meld-rs.rc");

    if let Err(e) = embed_resource::compile(
        "resources/windows/meld-rs.rc",
        macros.iter().map(String::as_str),
    )
    .manifest_optional()
    {
        panic!("build.rs: failed to compile Windows resources: {e:?}");
    }
}

#[cfg(not(windows))]
fn compile_windows_resources() {}

/// Directory shared with the schema/gresource/locale outputs
/// (`target/share`), derived from `OUT_DIR` (target/debug/build/meld-rs-xxx/out).
fn target_share_dir(out_dir: &Path) -> Option<PathBuf> {
    out_dir
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
        .map(|p| p.join("share"))
}

fn compile_schemas(out_dir: &Path) {
    // ── GSettings schema ──────────────────────────────────────────────
    let schema_dir = target_share_dir(out_dir).map(|p| p.join("glib-2.0").join("schemas"));

    let schema_src = "resources/gschemas/org.gnome.meld-rs.gschema.xml";

    if let Some(ref dir) = schema_dir {
        if let Err(e) = std::fs::create_dir_all(dir) {
            eprintln!(
                "build.rs: failed to create schema dir {}: {e}",
                dir.display()
            );
            return;
        }

        let dst = dir.join("org.gnome.meld-rs.gschema.xml");
        if let Err(e) = std::fs::copy(schema_src, &dst) {
            eprintln!("build.rs: failed to copy schema: {e}");
            return;
        }

        match std::process::Command::new("glib-compile-schemas")
            .arg(dir)
            .status()
        {
            Ok(status) if status.success() => {
                println!("cargo:warning=GSettings schemas compiled successfully");
            }
            Ok(status) => {
                eprintln!("build.rs: glib-compile-schemas exited with {status}");
            }
            Err(e) => {
                eprintln!("build.rs: glib-compile-schemas not found ({e})");
            }
        }
    }
}

fn compile_gresource(out_dir: &Path) {
    // ── GResource: language2.rng schema ────────────────────────────────
    let gresource_xml = "resources/gresources/meld-language-schema.gresource.xml";
    let gresource_out = out_dir.join("meld-language-schema.gresource");

    match std::process::Command::new("glib-compile-resources")
        .arg("--target")
        .arg(&gresource_out)
        .arg(&format!(
            "--sourcedir={}",
            std::path::Path::new("resources/gresources").display()
        ))
        .arg(gresource_xml)
        .status()
    {
        Ok(status) if status.success() => {
            println!("cargo:warning=GResource compiled successfully");
            println!("cargo:rustc-cfg=gresource_available");
        }
        Ok(status) => {
            eprintln!("build.rs: glib-compile-resources exited with {status}");
        }
        Err(e) => {
            eprintln!("build.rs: glib-compile-resources not found ({e})");
        }
    }
}

/// Compile the application icon into a GResource so it can be registered with
/// the GTK icon theme at startup (see `app::setup_app_icon`).
fn compile_icons(out_dir: &Path) {
    let gresource_xml = "resources/icons/meld-icons.gresource.xml";
    let gresource_out = out_dir.join("meld-icons.gresource");

    match std::process::Command::new("glib-compile-resources")
        .arg("--target")
        .arg(&gresource_out)
        .arg("--sourcedir=resources/icons")
        .arg(gresource_xml)
        .status()
    {
        Ok(status) if status.success() => {
            println!("cargo:warning=Icon GResource compiled successfully");
            println!("cargo:rustc-cfg=icons_available");
        }
        Ok(status) => {
            eprintln!("build.rs: glib-compile-resources exited with {status} for icons");
        }
        Err(e) => {
            eprintln!("build.rs: glib-compile-resources not found ({e}); app icon will be loaded from disk");
        }
    }
}

/// Compile every vendored `po/<lang>.po` catalog into
/// `target/share/locale/<lang>/LC_MESSAGES/meld-rs.mo`.
fn compile_translations(out_dir: &Path) {
    let Some(locale_dir) = target_share_dir(out_dir).map(|p| p.join("locale")) else {
        eprintln!("build.rs: cannot determine target share dir; skipping translations");
        return;
    };

    let po_dir = Path::new("po");
    let entries = match std::fs::read_dir(po_dir) {
        Ok(entries) => entries,
        Err(e) => {
            eprintln!("build.rs: cannot read {}: {e}", po_dir.display());
            return;
        }
    };

    let mut total = 0usize;
    let mut compiled = 0usize;

    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("po") {
            continue;
        }
        let Some(lang) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        total += 1;

        let dest_dir = locale_dir.join(lang).join("LC_MESSAGES");
        if let Err(e) = std::fs::create_dir_all(&dest_dir) {
            eprintln!(
                "build.rs: failed to create locale dir {}: {e}",
                dest_dir.display()
            );
            continue;
        }
        let dest = dest_dir.join("meld-rs.mo");

        match std::process::Command::new("msgfmt")
            .arg("-o")
            .arg(&dest)
            .arg(&path)
            .status()
        {
            Ok(status) if status.success() => compiled += 1,
            Ok(status) => {
                eprintln!(
                    "build.rs: msgfmt exited with {status} for {}",
                    path.display()
                );
            }
            Err(e) => {
                eprintln!("build.rs: msgfmt not found ({e}); UI text will fall back to English");
                return;
            }
        }
    }

    if compiled > 0 {
        println!("cargo:warning=Compiled {compiled}/{total} gettext catalogs");
    }
}

/// Generate the desktop entry into `target/share/applications/` with
/// `msgfmt --desktop`, falling back to the English template on failure.
fn compile_desktop_entry(out_dir: &Path) {
    let Some(apps_dir) = target_share_dir(out_dir).map(|p| p.join("applications")) else {
        eprintln!("build.rs: cannot determine target share dir; skipping desktop entry");
        return;
    };

    if let Err(e) = std::fs::create_dir_all(&apps_dir) {
        eprintln!(
            "build.rs: failed to create desktop entry dir {}: {e}",
            apps_dir.display()
        );
        return;
    }

    let template = "resources/org.gnome.meld-rs.desktop.in";
    let dest = apps_dir.join("org.gnome.meld-rs.desktop");

    match std::process::Command::new("msgfmt")
        .arg("--desktop")
        .arg(format!("--template={template}"))
        .arg("-d")
        .arg("po")
        .arg("-o")
        .arg(&dest)
        .status()
    {
        Ok(status) if status.success() => {
            println!("cargo:warning=Desktop entry generated successfully");
        }
        Ok(status) => {
            eprintln!(
                "build.rs: msgfmt exited with {status} for {template}; using English template"
            );
            copy_desktop_template(template, &dest);
        }
        Err(e) => {
            eprintln!("build.rs: msgfmt not found ({e}); using English template");
            copy_desktop_template(template, &dest);
        }
    }
}

fn copy_desktop_template(template: &str, dest: &Path) {
    if let Err(e) = std::fs::copy(template, dest) {
        eprintln!(
            "build.rs: failed to copy desktop template to {}: {e}",
            dest.display()
        );
    }
}

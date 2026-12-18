use slate::{app, engine, mcp, model, ofx};

/// Give Windows a stable taskbar identity. Without an explicit AppUserModelID
/// the taskbar can group Noda with the generic terminal/icon that launched it,
/// even after the executable resource has been embedded.
fn configure_windows_app_id() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
        use windows_sys::core::PCWSTR;

        const APP_ID: &[u16] = &[
            'N' as u16, 'o' as u16, 'd' as u16, 'a' as u16, '.' as u16, 'N' as u16, 'o' as u16,
            'd' as u16, 'a' as u16, 'l' as u16, '.' as u16, 'C' as u16, 'o' as u16, 'm' as u16,
            'p' as u16, 'o' as u16, 's' as u16, 'i' as u16, 't' as u16, 'o' as u16, 'r' as u16, 0,
        ];
        unsafe {
            let _ = SetCurrentProcessExplicitAppUserModelID(APP_ID.as_ptr() as PCWSTR);
        }
    }
}

/// Where the headless diagnostic modes drop their PNG. `NODA_TEMP_DIR`
/// overrides the platform temp directory, so scripts and CI runners can
/// collect the files without relying on a Windows-only path.
fn diagnostic_output(name: &str) -> String {
    let dir = std::env::var_os("NODA_TEMP_DIR")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    dir.join(name).to_string_lossy().into_owned()
}

fn main() -> eframe::Result<()> {
    // Installed first, so a panic during startup is reported too. A windowed
    // release build has no console: without this, a crash is an unexplained
    // disappearance.
    slate::crash::install();
    // stdio bridge to the live MCP endpoint of an already-open Noda GUI.
    // Desktop MCP clients can launch Noda this way without knowing about HTTP.
    if let Some(pos) = std::env::args().position(|a| a == "--mcp-attach") {
        let args: Vec<String> = std::env::args().collect();
        let port = args
            .get(pos + 1)
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(mcp::DEFAULT_PORT);
        let token = std::env::var("NODA_MCP_TOKEN").unwrap_or_default();
        if let Err(e) = mcp::attach_stdio(port, &token) {
            eprintln!("MCP attach bridge stopped: {e}");
        }
        return Ok(());
    }
    // Read-only snapshot bridge for a project file. It never opens a window
    // and never writes to the project.
    if std::env::args().any(|a| a == "--mcp") {
        let args: Vec<String> = std::env::args().collect();
        let Some(path) = args.get(2).cloned() else {
            eprintln!("usage: noda --mcp <file.noda>");
            return Ok(());
        };
        let project = match model::Project::load(std::path::Path::new(&path)) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("MCP project load FAILED: {}", e);
                return Ok(());
            }
        };
        if let Err(e) = mcp::serve(&project) {
            eprintln!("MCP bridge stopped: {}", e);
        }
        return Ok(());
    }
    // Headless diagnostic path: load a saved scene and render one node without
    // opening a window. This is used to reproduce viewer stalls exactly as the
    // UI would render them, including the proxy scale and the OFX upstream.
    if std::env::args().any(|a| a == "--project-render") {
        let args: Vec<String> = std::env::args().collect();
        let Some(path) = args.get(2).cloned() else {
            eprintln!(
                "usage: noda --project-render <file.noda> [node_id] [frame] [scale]"
            );
            return Ok(());
        };
        let project = match model::Project::load(std::path::Path::new(&path)) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("project load FAILED: {}", e);
                return Ok(());
            }
        };
        let id = args
            .get(3)
            .and_then(|s| s.parse::<model::NodeId>().ok())
            .or(project.viewer);
        let Some(id) = id else {
            eprintln!("project has no viewer node and no node id was supplied");
            return Ok(());
        };
        let frame = args
            .get(4)
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(project.current_frame);
        let scale = args
            .get(5)
            .and_then(|s| s.parse::<f32>().ok())
            .unwrap_or(1.0)
            .clamp(0.01, 1.0);
        // Optional view override, so one comp can produce reference frames for
        // several display transforms without editing the file.
        let mut colour = project.colour.clone();
        if let Some(view) = args.get(6) {
            colour.view = view.clone();
            colour.normalise();
        }
        let mut fmt = project.format.clone();
        fmt.width = ((fmt.width as f32 * scale).round() as u32).max(1);
        fmt.height = ((fmt.height as f32 * scale).round() as u32).max(1);
        let t0 = std::time::Instant::now();
        let mut renderer = engine::Renderer::new();
        renderer.set_preview_scale(scale);
        renderer.set_colour_config(colour.config().ok());
        match renderer.render(&project.graph, id, frame, &fmt) {
            Some(img) => {
                println!(
                    "project render id={} frame={} scale={} -> {}x{} center={:?} elapsed_ms={} colour={} logs={:?}",
                    id,
                    frame,
                    scale,
                    img.w,
                    img.h,
                    img.pixel_at(img.w / 2, img.h / 2),
                    t0.elapsed().as_millis(),
                    colour.summary(),
                    renderer.log.last()
                );
                // Write through the comp's display transform so the PNG is the
                // picture the viewer shows, not a raw sRGB encode of it.
                let encode = match colour.display_processor() {
                    Ok(Some(processor)) => engine::DisplayEncode::Ocio(processor),
                    Ok(None) => engine::DisplayEncode::Gamma(1.0),
                    Err(e) => {
                        eprintln!("colour management unavailable: {e}");
                        engine::DisplayEncode::Gamma(1.0)
                    }
                };
                let _ = engine::write_png_display(
                    img.as_ref(),
                    &diagnostic_output("project-render.png"),
                    0.0,
                    &encode,
                );
            }
            None => eprintln!("project render FAILED: no image returned"),
        }
        return Ok(());
    }
    if std::env::args().any(|a| a == "--ofx-node-render") {
        let args: Vec<String> = std::env::args().collect();
        let wanted = args
            .get(2)
            .cloned()
            .unwrap_or_else(|| "net.sf.cimg.CImgPlasma".into());
        let mut project = model::Project::default();
        project.format.width = 64;
        project.format.height = 64;
        project.format.fps = 24.0;
        let source = project
            .graph
            .add_node(model::NodeKind::Checkerboard, [0.0, 0.0]);
        let effect = project.graph.add_node(model::NodeKind::Ofx, [200.0, 0.0]);
        if let Some(n) = project.graph.node_mut(effect) {
            n.name = "OfxSmoke".into();
            n.params = ofx::default_params_for(&wanted);
            // Optional name=value overrides, e.g. `quality=2 mode=1`, let the
            // smoke test exercise the same parameter changes as the inspector.
            for arg in args.iter().skip(3) {
                let Some((name, raw)) = arg.split_once('=') else { continue };
                let key = format!("{}{}", ofx::OFX_PARAM_PREFIX, name);
                let Some(p) = n.param_mut(&key) else { continue };
                match &p.value {
                    model::Value::Enum(_) => {
                        if let Ok(i) = raw.parse::<usize>() {
                            p.value = model::Value::Enum(i);
                        }
                    }
                    model::Value::Int(_) => {
                        if let Ok(v) = raw.parse::<i32>() {
                            p.value = model::Value::Int(v);
                        }
                    }
                    model::Value::Float(_) => {
                        if let Ok(v) = raw.parse::<f32>() {
                            p.value = model::Value::Float(v);
                        }
                    }
                    model::Value::Bool(_) => {
                        p.value = model::Value::Bool(raw == "1" || raw.eq_ignore_ascii_case("true"));
                    }
                    _ => p.value = model::Value::Text(raw.into()),
                }
            }
        }
        project.graph.connect(source, effect, 0).expect("connect");
        let mut renderer = engine::Renderer::new();
        let Some(img) = renderer.render(&project.graph, effect, 0, &project.format) else {
            println!(
                "OFX node {} -> render FAILED logs={:?}",
                wanted,
                renderer.log.last()
            );
            return Ok(());
        };
        let nonzero = img
            .px
            .iter()
            .filter(|p| p[0].abs() + p[1].abs() + p[2].abs() > 0.001)
            .count();
        println!(
            "OFX node {} -> {}x{} center={:?} nonzero={} logs={:?}",
            wanted,
            img.w,
            img.h,
            img.pixel_at(img.w / 2, img.h / 2),
            nonzero,
            renderer.log.last()
        );
        engine::write_png(&img, &diagnostic_output("ofx-node.png"), 0.0, 1.0).expect("write");
        return Ok(());
    }
    if std::env::args().any(|a| a == "--ofx-render") {
        let args: Vec<String> = std::env::args().collect();
        let root = args.get(2).cloned();
        let wanted = args
            .get(3)
            .cloned()
            .unwrap_or_else(|| "net.sf.cimg.CImgPlasma".into());
        let plugins = match root {
            Some(root) => ofx::discover(&[std::path::PathBuf::from(root)]),
            None => ofx::discover(&ofx::default_roots()),
        };
        let p = plugins
            .iter()
            .find(|p| p.identifier == wanted)
            .unwrap_or_else(|| panic!("plugin {} not found", wanted));
        let d = ofx::describe(p).unwrap_or_else(|e| panic!("describe: {}", e));
        println!(
            "plugin {} label={} clips={:?} params={}",
            p.identifier,
            d.label,
            d.clips,
            d.params.len()
        );
        let w = 64usize;
        let h = 64usize;
        let mut img = engine::Image::new(w, h);
        for y in 0..h {
            for x in 0..w {
                img.px[y * w + x] = [x as f32 / w as f32, y as f32 / h as f32, 0.3, 1.0];
            }
        }
        let inputs: Vec<(&str, &engine::Image)> = d
            .clips
            .iter()
            .filter(|c| *c != "Output")
            .map(|c| (c.as_str(), &img))
            .collect();
        match ofx::render(p, &inputs, &[], w, h, 0.0, 24.0) {
            Ok(out) => {
                let nonzero = (0..out.h)
                    .map(|y| {
                        (0..out.w)
                            .map(|x| {
                                let px = out.pixel_at(x, y);
                                px[0] + px[1] + px[2]
                            })
                            .filter(|s| *s > 0.001)
                            .count()
                    })
                    .sum::<usize>();
                println!(
                    "render ok: {}x{} center={:?} nonzero={}",
                    out.w,
                    out.h,
                    out.pixel_at(out.w / 2, out.h / 2),
                    nonzero
                );
                engine::write_png(&out, &diagnostic_output("ofx-render.png"), 0.0, 1.0)
                    .expect("write");
            }
            Err(e) => println!("render FAILED: {}", e),
        }
        return Ok(());
    }
    if let Some(pos) = std::env::args().position(|a| a == "--ofx-scan") {
        let root = std::env::args().nth(pos + 1);
        let plugins = match root {
            Some(root) => ofx::discover(&[std::path::PathBuf::from(root)]),
            None => ofx::discover(&ofx::default_roots()),
        };
        println!("found {} image-effect plugins", plugins.len());
        for p in plugins.iter().take(40) {
            match ofx::describe(p) {
                Ok(d) => {
                    let mut kinds: std::collections::BTreeMap<&str, usize> =
                        std::collections::BTreeMap::new();
                    for param in &d.params {
                        *kinds.entry(param.kind.as_str()).or_default() += 1;
                        if std::env::var_os("NODA_OFX_TRACE").is_some() {
                            println!(
                                "    PARAM {} label={} kind={} default={:?} choices={:?}",
                                param.name, param.label, param.kind, param.default, param.choices
                            );
                        }
                    }
                    let kinds: Vec<String> = kinds
                        .iter()
                        .map(|(k, n)| format!("{}={}", k.trim_start_matches("OfxParamType"), n))
                        .collect();
                    println!(
                        "{} [{}] clips={:?} params={} ({})",
                        p.identifier,
                        d.label,
                        d.clips,
                        d.params.len(),
                        kinds.join(", ")
                    );
                    if std::env::var_os("NODA_OFX_TRACE").is_some() {
                        let mut keys: Vec<_> = d.props.iter().collect();
                        keys.sort_by_key(|(k, _)| *k);
                        for (k, v) in keys {
                            println!("    {} = {}", k, v);
                        }
                    }
                }
                Err(e) => println!("{} -> ERROR {}", p.identifier, e),
            }
        }
        return Ok(());
    }
    if std::env::args().any(|a| a == "--selftest") {
        let p = model::Project::demo();
        let mut r = engine::Renderer::new();
        let id = p.viewer.expect("viewer");
        let img = r.render(&p.graph, id, 18, &p.format).expect("render");
        println!(
            "size {}x{}  center {:?}  corner {:?}  q {:?}",
            img.w,
            img.h,
            img.pixel_at(img.w / 2, img.h / 2),
            img.pixel_at(10, 10),
            img.pixel_at(img.w / 4, img.h / 4)
        );
        let out = diagnostic_output("selftest.png");
        engine::write_png(&img, &out, 0.0, 1.0).expect("write");
        for n in &p.graph.nodes {
            if let Some(im) = r.render(&p.graph, n.id, 18, &p.format) {
                println!(
                    "{:<14} {}x{}  center {:?}  a@(0,0) {:.3}",
                    n.name,
                    im.w,
                    im.h,
                    im.pixel_at(im.w / 2, im.h / 2),
                    im.pixel_at(0, 0)[3]
                );
            }
        }
        println!("wrote {}", out);
        return Ok(());
    }
    if std::env::args().any(|a| a == "--crash-test") {
        // Deliberate panic, so the crash reporter can be checked without
        // waiting for a real failure. Exits with 101 and leaves a report.
        slate::crash::trace("crash reporter self-test");
        panic!("crash reporter self-test");
    }
    configure_windows_app_id();
    let project = startup_project();
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/noda.png"))
        .expect("bundled Noda icon should decode");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1520.0, 940.0])
            .with_min_inner_size([1100.0, 700.0])
            .with_title("Noda — nodal compositor")
            .with_icon(icon),
        ..Default::default()
    };
    eframe::run_native(
        "Noda",
        options,
        Box::new(move |cc| {
            Ok(Box::new(app::SlateApp::new_with_project(cc, project)))
        }),
    )
}

/// Project file passed on the command line: `noda scene.noda`.
///
/// This is also the reproducible entry point for a crash during project
/// loading, which otherwise needs a file dialog and cannot be scripted.
fn startup_project() -> Option<std::path::PathBuf> {
    const EXTENSIONS: &[&str] = &["noda"];
    std::env::args_os().skip(1).find_map(|arg| {
        let path = std::path::PathBuf::from(arg);
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        if EXTENSIONS.contains(&ext.as_str()) && path.is_file() {
            Some(path)
        } else {
            None
        }
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn noda_icon_decodes_as_a_window_icon() {
        let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/noda.png"))
            .expect("noda.png should decode");
        assert!(icon.width > 0 && icon.height > 0);
        assert_eq!(icon.rgba.len(), icon.width as usize * icon.height as usize * 4);
        assert_eq!(
            include_bytes!("../assets/noda.png"),
            include_bytes!("../assets/nodaAlt.png"),
            "the window icon should use the supplied alternative artwork"
        );
    }

    #[test]
    fn windows_icon_resources_are_declared() {
        let ico = include_bytes!("../assets/noda.ico");
        assert_eq!(u16::from_le_bytes([ico[0], ico[1]]), 0, "ICO reserved field");
        assert_eq!(u16::from_le_bytes([ico[2], ico[3]]), 1, "ICO type");
        let count = u16::from_le_bytes([ico[4], ico[5]]);
        assert!(count >= 5, "expected a multi-resolution ICO, got {}", count);

        let rc = include_str!("../assets/noda.rc");
        assert!(rc.contains("1 ICON \"noda.ico\""));
        assert!(rc.contains("1 24 \"noda.manifest\""));

        let manifest = include_str!("../assets/noda.manifest");
        assert!(manifest.contains("Noda.Nodal.Compositor"));
        assert!(manifest.contains("dpiAware"));
    }

    #[test]
    fn diagnostic_output_keeps_the_stable_file_name_in_a_temp_dir() {
        let path = std::path::PathBuf::from(super::diagnostic_output("selftest.png"));
        assert_eq!(
            path.file_name().and_then(|n| n.to_str()),
            Some("selftest.png")
        );
        assert!(path.parent().is_some());
    }
}

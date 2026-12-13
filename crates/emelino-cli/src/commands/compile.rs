use emelino_cli::{config::Config, errors, frontend, upstream_adapter};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

enum Input {
    Source(PathBuf),
    Flow(PathBuf),
    Backend(PathBuf),
}

pub struct Options {
    input: Input,
    out_dir: PathBuf,
    emit_c: bool,
    core_opt: bool,
    config: Option<PathBuf>,
}

pub fn parse(args: impl Iterator<Item = OsString>) -> Result<Options, String> {
    let mut args = args;
    let emit_c = match args.next().as_deref() {
        Some(command) if command == "build" => true,
        Some(command) if command == "flow" => false,
        _ => return Err(format!("expected `flow` or `build`\n\n{}", crate::HELP)),
    };
    let mut input = None;
    let mut out_dir = None;
    let mut config = None;
    let mut core_opt = false;
    while let Some(arg) = args.next() {
        if arg == "--core-opt" {
            if core_opt {
                return Err("--core-opt was specified more than once".into());
            }
            core_opt = true;
        } else if arg == "--out-dir" {
            if out_dir.is_some() {
                return Err("--out-dir was specified more than once".into());
            }
            out_dir = Some(next_path(&mut args, "--out-dir")?);
        } else if arg == "--config" {
            if config.is_some() {
                return Err("--config was specified more than once".into());
            }
            config = Some(next_path(&mut args, "--config")?);
        } else if arg == "--input" {
            if !emit_c || input.is_some() {
                return Err("--input requires build and exactly one input".into());
            }
            input = Some(Input::Backend(next_path(&mut args, "--input")?));
        } else if arg == "--flow" {
            if !emit_c || input.is_some() {
                return Err("--flow requires `build` and exactly one input".into());
            }
            input = Some(Input::Flow(next_path(&mut args, "--flow")?));
        } else if arg.to_string_lossy().starts_with('-') {
            return Err(format!("unknown option: {}", arg.to_string_lossy()));
        } else if input.is_none() {
            input = Some(Input::Source(arg.into()));
        } else {
            return Err("expected exactly one input".into());
        }
    }
    let input = input.ok_or("missing input")?;
    if core_opt && !matches!(input, Input::Source(_)) {
        return Err("--core-opt requires source input".into());
    }
    if matches!(input, Input::Flow(_)) {
        if config.is_some() {
            return Err("legacy --flow replay does not accept --config".into());
        }
    } else if config.is_none() {
        return Err("--config is required for source and backend inputs".into());
    }
    Ok(Options {
        input,
        out_dir: out_dir.ok_or("missing --out-dir")?,
        emit_c,
        core_opt,
        config,
    })
}

fn next_path(args: &mut impl Iterator<Item = OsString>, flag: &str) -> Result<PathBuf, String> {
    let value = args
        .next()
        .ok_or_else(|| format!("missing path for {flag}"))?;
    if value.is_empty() || value.to_string_lossy().starts_with('-') {
        return Err(format!("missing path for {flag}"));
    }
    Ok(value.into())
}

fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))
}

fn write(directory: &Path, name: &str, contents: &str) -> Result<(), String> {
    let path = directory.join(name);
    std::fs::write(&path, contents).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

pub fn run(options: Options) -> Result<(), String> {
    if let Input::Flow(path) = &options.input {
        let artifact = emelino_compiler::from_json(&read(path)?)?;
        let c = emelino_compiler::compile(&artifact)?;
        std::fs::create_dir_all(&options.out_dir).map_err(|e| e.to_string())?;
        write(&options.out_dir, "program.c", &c.source)?;
        return write(&options.out_dir, "program.h", &c.header);
    }
    let config = Config::from_json(&read(options.config.as_deref().ok_or("missing --config")?)?)?;
    config.options()?;
    let (input, dump) = match &options.input {
        Input::Source(path) => {
            let pairs = config.export_pairs()?;
            let entry_name = path
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or("entry filename must be UTF-8")?;
            let directory = path.parent().unwrap_or(Path::new("."));
            let mut sources = vec![(entry_name.to_owned(), read(path)?)];
            for source in &config.sources {
                let module = Path::new(source);
                if module
                    .components()
                    .any(|part| !matches!(part, std::path::Component::Normal(_)))
                {
                    return Err(format!("source must be a relative module path: {source}"));
                }
                sources.push((source.clone(), read(&directory.join(module))?));
            }
            let supplied: Vec<_> = sources
                .iter()
                .map(|(name, text)| frontend::Source { name, text })
                .collect();
            let generated =
                frontend::generate_with_options(&supplied, entry_name, path, options.core_opt)?;
            let program = upstream_adapter::adapt(&generated.module, &pairs)?;
            config.validate_entry(&program)?;
            (
                emelino_compiler::BackendInput::new(program).map_err(errors)?,
                Some(generated.dump),
            )
        }
        Input::Backend(path) => {
            config.validate_replay()?;
            let input = emelino_compiler::BackendInput::from_json(&read(path)?).map_err(errors)?;
            config.validate_entry(input.program())?;
            (input, None)
        }
        Input::Flow(_) => unreachable!(),
    };
    save(input, dump, &config, &options.out_dir, options.emit_c)
}

pub fn save(
    input: emelino_compiler::BackendInput,
    dump: Option<String>,
    config: &Config,
    out_dir: &Path,
    emit_c: bool,
) -> Result<(), String> {
    let backend_options = config.options()?;
    // Compile and serialize before changing output files, including `flow`: the
    // saved contract must be accepted by the backend with these resource limits.
    let output = input.compile(&backend_options).map_err(errors)?;
    let json = input.to_json().map_err(errors)?;
    let replay = serde_json::to_string_pretty(&config.replay()).map_err(|e| e.to_string())?;
    for file in &output.files {
        if Path::new(&file.path)
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
        {
            return Err(format!("invalid generated path: {}", file.path));
        }
    }
    std::fs::create_dir_all(out_dir)
        .map_err(|e| format!("cannot create {}: {e}", out_dir.display()))?;
    write(out_dir, "program.backend.json", &json)?;
    write(out_dir, "program.config.json", &replay)?;
    if let Some(dump) = dump {
        write(out_dir, "program.flow.txt", &dump)?;
    }
    if emit_c {
        for file in output.files {
            let path = out_dir.join(&file.path);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
            }
            write(out_dir, &file.path, &file.contents)?;
        }
    }
    Ok(())
}

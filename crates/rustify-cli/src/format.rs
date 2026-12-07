use rustify_core::{Error, Result, StatusCode};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};

const HELP: &str = "Format Rustify Rust code using the installed Rust formatter

Usage: rustify fmt [--check] [--manifest-path <Cargo.toml>]
       rustify fmt [--check] [--edition <edition>] <file.rs>...
       rustify fmt --stdin [--check] [--edition <edition>]

With no files, format the Cargo workspace and local path dependencies in place.
Explicit files are formatted in place, including their out-of-line modules.
--stdin reads Rust source from stdin and writes formatted source to stdout.
--check reports differences and exits nonzero without writing files.
--edition accepts 2015, 2018, 2021, or 2024 (default for files/stdin: 2024).
Workspace mode uses each package's Cargo edition.
--config-path <file> uses an explicit rustfmt configuration in any mode.
Use -- before filenames beginning with a dash.

Requires cargo and rustfmt on PATH. Install rustfmt with: rustup component add rustfmt
Existing rustfmt.toml/.rustfmt.toml settings are respected.
";

fn error(message: impl Into<String>) -> Error {
    Error::new(
        StatusCode::BAD_REQUEST,
        "RUSTIFY_FMT_001",
        message,
        "Run rustify fmt --help for supported arguments.",
    )
}

pub fn run(arguments: &[OsString]) -> Result<ExitCode> {
    if arguments == ["--help"] || arguments == ["-h"] {
        print!("{HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut check = false;
    let mut stdin = false;
    let mut edition = None;
    let mut manifest = None;
    let mut config = None;
    let mut files = Vec::new();
    let mut positional = false;
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        if positional {
            files.push(PathBuf::from(argument));
            continue;
        }
        match argument.to_str() {
            Some("--") => positional = true,
            Some("--check") if !check => check = true,
            Some("--stdin") if !stdin => stdin = true,
            Some("--edition") if edition.is_none() => {
                let value = arguments.next().ok_or_else(|| error("Missing edition"))?;
                if !matches!(value.to_str(), Some("2015" | "2018" | "2021" | "2024")) {
                    return Err(error("Edition must be 2015, 2018, 2021, or 2024"));
                }
                edition = Some(value);
            }
            Some("--manifest-path") if manifest.is_none() => {
                manifest =
                    Some(PathBuf::from(arguments.next().ok_or_else(|| {
                        error("--manifest-path requires a Cargo.toml path")
                    })?));
            }
            Some("--config-path") if config.is_none() => {
                config = Some(PathBuf::from(arguments.next().ok_or_else(|| {
                    error("--config-path requires a configuration file")
                })?));
            }
            Some(value) if value.starts_with('-') => {
                return Err(error(format!("Unknown or repeated argument: {value}")));
            }
            _ => files.push(PathBuf::from(argument)),
        }
    }
    if stdin && (!files.is_empty() || manifest.is_some()) {
        return Err(error(
            "--stdin cannot be combined with files or --manifest-path",
        ));
    }
    if manifest.is_some() && !files.is_empty() {
        return Err(error("--manifest-path cannot be combined with files"));
    }
    let workspace = !stdin && files.is_empty();
    if workspace && edition.is_some() {
        return Err(error(
            "Workspace editions come from Cargo.toml; omit --edition",
        ));
    }
    // Validate every input before starting a formatter that may write files.
    for file in &mut files {
        if file.extension().is_none_or(|extension| extension != "rs") || !file.is_file() {
            return Err(error(format!(
                "Expected a Rust source file: {}",
                file.display()
            )));
        }
        *file = file
            .canonicalize()
            .map_err(|cause| error(cause.to_string()))?;
    }
    for path in [&mut manifest, &mut config].into_iter().flatten() {
        if !path.is_file() {
            return Err(error(format!("Expected a file: {}", path.display())));
        }
        *path = path
            .canonicalize()
            .map_err(|cause| error(cause.to_string()))?;
    }

    let mut command = if workspace {
        let mut command = Command::new("cargo");
        command.args(["fmt", "--all"]);
        if let Some(manifest) = manifest {
            command.arg("--manifest-path").arg(manifest);
        }
        command.arg("--");
        command
    } else {
        let mut command = Command::new("rustfmt");
        command
            .arg("--edition")
            .arg(edition.map_or("2024".as_ref(), |v| v.as_os_str()));
        if stdin {
            command.args(["--emit", "stdout"]);
        }
        command
    };
    if check && !stdin {
        command.arg("--check");
    }
    if let Some(config) = config {
        command.arg("--config-path").arg(config);
    }
    command.args(files);
    if stdin && check {
        return check_stdin(&mut command);
    }
    command.stdin(if stdin {
        Stdio::inherit()
    } else {
        Stdio::null()
    });
    // Inherit output so diffs and source remain plain text, and large stdin/stdout
    // streams cannot deadlock on parent-owned pipes. Never invoke a shell.
    let status = command.status().map_err(start_error)?;
    Ok(exit_code(status))
}

fn start_error(cause: std::io::Error) -> Error {
    Error::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "RUSTIFY_FMT_002",
        format!("Could not start the Rust formatter: {cause}"),
        "Ensure cargo and rustfmt are on PATH; run rustup component add rustfmt.",
    )
}

fn exit_code(status: std::process::ExitStatus) -> ExitCode {
    ExitCode::from(
        status
            .code()
            .and_then(|code| u8::try_from(code).ok())
            .unwrap_or(1),
    )
}

// rustfmt's --check does not check stdin. Compare the formatted bytes ourselves.
fn check_stdin(command: &mut Command) -> Result<ExitCode> {
    let mut source = Vec::new();
    std::io::stdin()
        .read_to_end(&mut source)
        .map_err(|cause| error(cause.to_string()))?;
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(start_error)?;
    let mut input = child.stdin.take().expect("piped stdin");
    let (output, written) = std::thread::scope(|scope| {
        let source = &source;
        let writer = scope.spawn(move || input.write_all(source));
        let output = child.wait_with_output();
        (output, writer.join())
    });
    let output = output.map_err(|cause| error(cause.to_string()))?;
    if !output.status.success() {
        return Ok(exit_code(output.status));
    }
    written
        .map_err(|_| error("Formatter input writer failed"))?
        .map_err(|cause| error(cause.to_string()))?;
    if source == output.stdout {
        Ok(ExitCode::SUCCESS)
    } else {
        eprintln!("stdin needs formatting");
        Ok(ExitCode::FAILURE)
    }
}

use std::env;
use std::ffi::{OsStr, OsString};

use clap::builder::OsStringValueParser;
use clap::error::ErrorKind;
use clap::{Arg, ArgAction, Command};
use serde_json::Value;

pub enum ServeMode {
    Prod,
    Dev,
}

impl ServeMode {
    pub fn from_mode(mode: &OsStr) -> Option<Self> {
        match mode.to_str()? {
            "prod" => Some(Self::Prod),
            "dev" => Some(Self::Dev),
            _ => None,
        }
    }

    pub fn default_port(&self) -> u16 {
        match self {
            Self::Prod => 80,
            Self::Dev => 8080,
        }
    }
}

pub struct Config {
    pub mode: OsString,
    pub command: Subcommand,
}

pub enum Subcommand {
    DagProcessor,
    TaskWorker {
        database: String,
        run: i64,
        attempt: uuid::Uuid,
    },
    TaskSupervisor {
        database: String,
        generation: uuid::Uuid,
        lease_fd: i32,
    },
    Show,
    Scheduler,
    Serve {
        port: Option<u16>,
    },
    SchedulerStatus {
        database: OsString,
    },
    Dags {
        import_errors: bool,
        output: String,
    },
}

#[derive(Debug)]
pub struct CliExit {
    pub code: u8,
    pub message: String,
}

impl CliExit {
    fn validation(message: impl Into<String>) -> Self {
        Self {
            code: 1,
            message: message.into(),
        }
    }
}

#[derive(Default)]
struct Environment {
    mode: Option<OsString>,
    serve: Option<OsString>,
}

impl Environment {
    fn read() -> Self {
        let mut settings = Self::default();
        // Settings matched environment keys case-insensitively, taking the last match.
        for (key, value) in env::vars_os() {
            if key.eq_ignore_ascii_case("RIIR_MODE") {
                settings.mode = Some(value);
            } else if key.eq_ignore_ascii_case("RIIR_SERVE") {
                settings.serve = Some(value);
            }
        }
        settings
    }
}

fn dag_command(name: &'static str, about: &'static str) -> Command {
    Command::new(name)
        .about(about)
        .arg(
            Arg::new("local")
                .long("local")
                .action(ArgAction::SetTrue)
                .help("Parse local DAG files (the default)"),
        )
        .arg(
            Arg::new("output")
                .short('o')
                .long("output")
                .value_parser(["table", "json"])
                .default_value("table"),
        )
}

fn command() -> Command {
    let database = Arg::new("database")
        .required(true)
        .allow_hyphen_values(true)
        .value_parser(clap::builder::NonEmptyStringValueParser::new());
    Command::new("riir-airflow")
        .subcommand(Command::new("dag-processor").hide(true))
        .subcommand(
            Command::new("task-worker")
                .hide(true)
                .arg(database.clone())
                .arg(
                    Arg::new("run")
                        .required(true)
                        .value_parser(clap::value_parser!(i64)),
                )
                .arg(
                    Arg::new("attempt")
                        .required(true)
                        .value_parser(clap::value_parser!(uuid::Uuid)),
                ),
        )
        .subcommand(
            Command::new("task-supervisor")
                .hide(true)
                .arg(database)
                .arg(
                    Arg::new("generation")
                        .required(true)
                        .value_parser(clap::value_parser!(uuid::Uuid)),
                )
                .arg(
                    Arg::new("lease_fd")
                        .required(true)
                        .value_parser(clap::value_parser!(i32).range(0..)),
                ),
        )
        .about("riir-airflow CLI")
        .version(env!("CARGO_PKG_VERSION"))
        .disable_help_subcommand(true)
        .arg(
            Arg::new("mode")
                .long("mode")
                .value_name("str")
                .allow_negative_numbers(true)
                .help("Execution mode [default: dev]")
                .value_parser(OsStringValueParser::new()),
        )
        .subcommand(
            Command::new("serve")
                .about("Start the HTTP server")
                .arg(
                    Arg::new("port")
                        .long("port")
                        .value_name("int|null")
                        .allow_negative_numbers(true)
                        .value_parser(OsStringValueParser::new())
                        .help("Override the listening port (0–65535)"),
                )
                .args_override_self(true),
        )
        .subcommand(Command::new("show").about("Print the current mode"))
        .subcommand(Command::new("scheduler").about("Run the native SQLite scheduler"))
        .subcommand(
            Command::new("dags")
                .about("Inspect local DAG files")
                .subcommand_required(true)
                .subcommand(dag_command("list", "List local DAGs"))
                .subcommand(dag_command(
                    "list-import-errors",
                    "List local DAG import errors",
                )),
        )
        .subcommand(
            Command::new("scheduler-status")
                .about("Read scheduler state counts from an Airflow SQLite database")
                .arg(
                    Arg::new("database")
                        .long("database")
                        .value_name("PATH")
                        .required(true)
                        .value_parser(OsStringValueParser::new()),
                ),
        )
        .args_override_self(true)
}

pub fn parse(args: Vec<OsString>, program: &str) -> Result<Config, CliExit> {
    let mut args = args.into_iter().peekable();
    let args = std::iter::from_fn(|| {
        let mut arg = args.next()?;
        // The previous parser accepted separated negative decimals such as -.5.
        // Use clap's attached-value syntax to preserve that spelling.
        if (arg == "--mode" || arg == "--port")
            && args
                .peek()
                .and_then(|value| value.to_str()?.strip_prefix("-."))
                .is_some_and(|digits| {
                    !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
                })
        {
            arg.push("=");
            arg.push(args.next().unwrap());
        }
        Some(arg)
    });
    let mut parser = command().bin_name(program);
    let mut matches = parser
        .try_get_matches_from_mut(std::iter::once(OsString::from(program)).chain(args))
        .map_err(|error| CliExit {
            code: if matches!(
                error.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            ) {
                0
            } else {
                2
            },
            message: error.to_string(),
        })?;

    let environment = Environment::read();
    let mode = matches.remove_one::<OsString>("mode");
    if mode.as_deref() == Some(OsStr::new("null")) {
        return Err(CliExit::validation(
            "mode: Input should be a valid string\n",
        ));
    }

    let command = match matches.remove_subcommand() {
        Some((name, _)) if name == "dag-processor" => Subcommand::DagProcessor,
        Some((name, mut args)) if name == "task-worker" => Subcommand::TaskWorker {
            database: args.remove_one("database").unwrap(),
            run: args.remove_one("run").unwrap(),
            attempt: args.remove_one("attempt").unwrap(),
        },
        Some((name, mut args)) if name == "task-supervisor" => Subcommand::TaskSupervisor {
            database: args.remove_one("database").unwrap(),
            generation: args.remove_one("generation").unwrap(),
            lease_fd: args.remove_one("lease_fd").unwrap(),
        },
        Some((name, _)) if name == "show" => Subcommand::Show,
        Some((name, _)) if name == "scheduler" => Subcommand::Scheduler,
        Some((name, mut args)) if name == "scheduler-status" => Subcommand::SchedulerStatus {
            database: args.remove_one::<OsString>("database").unwrap(),
        },
        Some((name, mut args)) if name == "dags" => {
            let (name, mut args) = args.remove_subcommand().unwrap();
            Subcommand::Dags {
                import_errors: name == "list-import-errors",
                output: args.remove_one::<String>("output").unwrap(),
            }
        }
        Some((_, args)) => resolve_serve(args, environment.serve.as_deref())?,
        None => {
            let help = parser.render_help();
            return Err(CliExit::validation(format!(
                "Error: CLI subcommand is required\n\n{help}"
            )));
        }
    };

    Ok(Config {
        mode: mode.or(environment.mode).unwrap_or_else(|| "dev".into()),
        command,
    })
}

fn resolve_serve(
    mut args: clap::ArgMatches,
    env_serve: Option<&OsStr>,
) -> Result<Subcommand, CliExit> {
    // Malformed JSON and non-objects left the selected command's defaults intact.
    let fields = env_serve
        .and_then(OsStr::to_str)
        .and_then(|value| serde_json::from_str::<Value>(value).ok())
        .and_then(|value| match value {
            Value::Object(fields) => Some(fields),
            _ => None,
        })
        .unwrap_or_default();
    let field = |name: &str| {
        // The last case-insensitive match wins, including when spellings differ.
        fields
            .iter()
            .rfind(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value)
    };
    let port = match args.remove_one::<OsString>("port") {
        Some(value) if value == "null" => None,
        Some(value) => Some(parse_port_string(value.to_str().unwrap_or_default())?),
        None => match field("port") {
            Some(Value::Null) | None => None,
            Some(Value::String(value)) => Some(parse_port_string(value)?),
            Some(Value::Bool(value)) => Some(u16::from(*value)),
            Some(Value::Number(value)) => {
                Some(parse_port_number(value.as_f64().ok_or_else(invalid_port)?)?)
            }
            _ => return Err(invalid_port()),
        },
    };
    Ok(Subcommand::Serve { port })
}

fn invalid_port() -> CliExit {
    CliExit::validation("serve.port: Input should be a valid integer\n")
}

fn parse_port_string(value: &str) -> Result<u16, CliExit> {
    let value = value.trim();
    let digits = value.strip_prefix(['+', '-']).unwrap_or(value);
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, "0"));
    // Integral strings may include digit separators and a zero decimal part.
    let valid_whole = whole
        .split('_')
        .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()));
    if !valid_whole || fraction.is_empty() || !fraction.bytes().all(|byte| byte == b'0') {
        return Err(invalid_port());
    }
    parse_port_number(value.replace('_', "").parse().map_err(|_| invalid_port())?)
}

fn parse_port_number(value: f64) -> Result<u16, CliExit> {
    if value.fract() != 0.0 {
        Err(invalid_port())
    } else if value < 0.0 {
        Err(CliExit::validation(
            "serve.port: Input should be greater than or equal to 0\n",
        ))
    } else if value > f64::from(u16::MAX) {
        Err(CliExit::validation(
            "serve.port: Input should be less than or equal to 65535\n",
        ))
    } else {
        Ok(value as u16)
    }
}

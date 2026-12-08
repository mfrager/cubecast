//! `onto` command-line entry point.

use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::{CommandFactory, Parser};
use ontology_api::ServeOptions;
use ontology_cli::cli::{self, Action, Cli, Connection};
use ontology_cli::CliResult;
use ontology_core::command::{
    Command, ExternalCommand, JobCommand, OntologyCommand, RdfCommand, SemanticCommand,
    TaxonomyCommand,
};
use ontology_core::config::Config;
use ontology_core::id::Id;
use ontology_core::tracing::init_tracing;
use serde_json::json;

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("onto: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> CliResult<()> {
    let connection = Connection::resolve(&cli)?;
    let action = cli::action(cli.command)?;
    if matches!(action, Action::Shell) {
        return shell(connection).await;
    }
    perform(connection, action).await
}

async fn perform(connection: Connection, action: Action) -> CliResult<()> {
    match action {
        Action::Server(args) => {
            let path = args
                .config
                .or_else(|| std::env::var("ONTO_CONFIG").ok().map(PathBuf::from));
            let config = Config::load(path.as_deref())?;
            init_tracing(&config.logging);
            let mut options = ServeOptions::from_env(config);
            if let Some(bind) = args.bind {
                options.bind = bind;
            }
            if let Some(api_key) = connection.api_key {
                options.api_key = Some(api_key);
            }
            ontology_api::serve(options).await?;
            Ok(())
        }
        Action::Config => connection.print(&json!({
            "server": connection.server,
            "authentication": connection.api_key.is_some(),
            "output": connection.output,
            "dryRun": connection.dry_run,
        })),
        Action::Watch { id, interval_secs } => watch(&connection, &id, interval_secs).await,
        Action::Download {
            key,
            format,
            output,
        } => connection.download(&key, &format, &output).await,
        Action::Command(invocation) => {
            if let Some(prompt) = confirmation(&invocation.command) {
                connection.confirm(prompt)?;
            }
            connection.execute(invocation).await
        }
        Action::QueryStream { request, options } => {
            connection.stream_query(&request, &options).await
        }
        Action::Eval(action) => run_eval_action(&connection, action).await,
        Action::Shell => Err("the shell is already running".into()),
    }
}

fn confirmation(command: &Command) -> Option<&'static str> {
    match command {
        Command::Rdf(RdfCommand::DeleteInstance { .. }) => Some("Delete this instance?"),
        Command::Rdf(RdfCommand::DeleteStatements { .. }) => Some("Delete these statements?"),
        Command::Rdf(RdfCommand::ClearGraph { .. }) => Some("Clear this graph?"),
        Command::Ontology(OntologyCommand::DeleteClass { .. }) => Some("Delete this class?"),
        Command::Ontology(OntologyCommand::DeleteProperty { .. }) => Some("Delete this property?"),
        Command::Ontology(OntologyCommand::DeleteOntology { .. }) => {
            Some("Delete this ontology and its versions?")
        }
        Command::Taxonomy(
            TaxonomyCommand::DeleteScheme { .. }
            | TaxonomyCommand::DeleteConcept { .. }
            | TaxonomyCommand::DeleteCollection { .. }
            | TaxonomyCommand::MergeSchemes { .. },
        ) => Some("Apply this destructive taxonomy change?"),
        Command::External(ExternalCommand::Delete { .. }) => Some("Delete this external ontology?"),
        Command::Semantic(SemanticCommand::DeleteEmbeddings { .. }) => {
            Some("Delete these embeddings?")
        }
        Command::Registry(
            ontology_core::command::RegistryCommand::Publish { .. }
            | ontology_core::command::RegistryCommand::ArchiveRelease { .. },
        ) => Some("Publish or archive this release?"),
        Command::Project(ontology_core::command::ProjectCommand::Accept { .. }) => {
            Some("Accept this deliverable against registry evidence?")
        }
        _ => None,
    }
}

async fn watch(connection: &Connection, id: &Id, interval_secs: u64) -> CliResult<()> {
    loop {
        let value = connection
            .send(&Command::Job(JobCommand::Get { id: id.clone() }))
            .await?;
        let state = value
            .get("state")
            .and_then(|state| state.as_str())
            .unwrap_or("unknown");
        let progress = value
            .get("progress")
            .and_then(|progress| progress.as_f64())
            .unwrap_or(0.0);
        eprintln!("{id} {state} {:.0}%", progress * 100.0);
        if matches!(state, "completed" | "failed" | "cancelled") {
            return connection.print(&value);
        }
        tokio::time::sleep(Duration::from_secs(interval_secs.max(1))).await;
    }
}

async fn shell(connection: Connection) -> CliResult<()> {
    println!(
        "onto shell {} — type `help` for commands, `quit` to exit",
        env!("CARGO_PKG_VERSION")
    );
    let mut history = load_history();
    loop {
        let Some(line) = read_line("onto> ")? else {
            break;
        };
        let line = line.trim().to_owned();
        if line.is_empty() {
            continue;
        }
        let mut line = line;
        while line.ends_with('\\') {
            line.pop();
            let Some(next) = read_line("   ...> ")? else {
                break;
            };
            line.push(' ');
            line.push_str(next.trim());
        }
        if matches!(line.as_str(), "quit" | "exit" | ":q") {
            break;
        }
        if line == "help" {
            println!("{}", Cli::command().render_help());
            continue;
        }
        if line == "history" {
            for (index, entry) in history.iter().enumerate() {
                println!("{:>4}  {entry}", index + 1);
            }
            continue;
        }
        history.push(line.clone());
        append_history(&line);
        let Some(tokens) = shlex::split(&line) else {
            eprintln!("onto: unbalanced quotes");
            continue;
        };
        let parsed = match Cli::try_parse_from(std::iter::once("onto".to_owned()).chain(tokens)) {
            Ok(parsed) => parsed,
            Err(error) => {
                println!("{error}");
                continue;
            }
        };
        match cli::action(parsed.command) {
            Ok(Action::Shell) => eprintln!("onto: already in the shell"),
            Ok(Action::Server(_)) => eprintln!("onto: start the server from a separate process"),
            Ok(Action::Download {
                key,
                format,
                output,
            }) => {
                if let Err(error) = connection.download(&key, &format, &output).await {
                    eprintln!("onto: {error}");
                }
            }
            Ok(action) => {
                if let Err(error) = perform(connection.clone(), action).await {
                    eprintln!("onto: {error}");
                }
            }
            Err(error) => eprintln!("onto: {error}"),
        }
    }
    Ok(())
}

fn read_line(prompt: &str) -> CliResult<Option<String>> {
    print!("{prompt}");
    std::io::stdout().flush()?;
    let mut line = String::new();
    let read = std::io::stdin().lock().read_line(&mut line)?;
    if read == 0 {
        return Ok(None);
    }
    Ok(Some(line))
}

fn history_path() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".onto_history"))
}

fn load_history() -> Vec<String> {
    let Some(path) = history_path() else {
        return Vec::new();
    };
    std::fs::read_to_string(path)
        .map(|document| {
            document
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn append_history(line: &str) {
    let Some(path) = history_path() else {
        return;
    };
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{line}");
    }
}

/// Keeps the terminal helper import used on platforms without a TTY.
#[allow(dead_code)]
fn tty() -> bool {
    std::io::stdin().is_terminal()
}

async fn run_eval_action(connection: &crate::cli::Connection, action: crate::cli::EvalAction) -> CliResult<()> {
    use crate::cli::EvalAction;
    use std::collections::HashMap;
    match action {
        EvalAction::List => {
            let specs = ontology_eval::registry();
            connection.print(&serde_json::to_value(&specs)?)
        }
        EvalAction::Fetch { eval, limit, out } => {
            let Some(spec) = ontology_eval::lookup(&eval) else {
                return Err(format!("unknown eval `{eval}`; see `onto eval list`").into());
            };
            let out = out.unwrap_or_else(|| std::path::PathBuf::from(format!("data/evals/{eval}")));
            connection.print(&serde_json::json!({
                "eval": spec.id,
                "hf_dataset": spec.hf_dataset,
                "limit": limit,
                "out": out.display().to_string(),
                "next": format!("python3 scripts/eval_fetch.py --eval {eval} --limit {limit} --out {}", out.display()),
                "note": "fetch runs offline from this CLI; the python helper uses the HF datasets library (no LLM).",
            }))
        }
        EvalAction::Run { eval, stage, gold, pred, report } => {
            let Some(spec) = ontology_eval::lookup(&eval) else {
                return Err(format!("unknown eval `{eval}`; see `onto eval list`").into());
            };
            let Some(stage) = ontology_eval::EvalStage::parse(&stage) else {
                return Err(format!("unknown stage `{stage}`; use sample10|sample100|full|final").into());
            };
            let gold_rows = read_answer_file(&gold)?;
            let pred_rows = read_answer_file(&pred)?;
            let pred_by_id: HashMap<String, Vec<String>> =
                pred_rows.into_iter().collect();
            let mut pairs: Vec<(Vec<String>, Vec<String>)> = Vec::new();
            let mut ordered = gold_rows;
            ordered.sort_by(|a, b| a.0.cmp(&b.0));
            let cap = stage.limit().unwrap_or(usize::MAX);
            for (id, gold_answers) in ordered.into_iter().take(cap) {
                let pred_answers = pred_by_id.get(&id).cloned().unwrap_or_default();
                pairs.push((gold_answers, pred_answers));
            }
            let refs: Vec<(&[String], &[String])> =
                pairs.iter().map(|(g, pr)| (g.as_slice(), pr.as_slice())).collect();
            let (correct, _) = ontology_eval::score_batch(&refs);
            let report_value = ontology_eval::build_report(&spec, stage, correct, pairs.len());
            let json = serde_json::to_value(&report_value)?;
            if let Some(path) = report {
                std::fs::write(&path, serde_json::to_string_pretty(&json)?)?;
                eprintln!("wrote {}", path.display());
            }
            connection.print(&json)?;
            if !report_value.passed {
                return Err(format!(
                    "eval `{eval}` stage `{}` below gate: {:.1}% < 50%; fix problems and re-run before advancing",
                    report_value.stage,
                    report_value.accuracy * 100.0
                )
                .into());
            }
            Ok(())
        }
        EvalAction::Gate { report } => {
            let text = std::fs::read_to_string(&report)?;
            let value: serde_json::Value = serde_json::from_str(&text)?;
            let accuracy = value.get("accuracy").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let passed = ontology_eval::passes_gate(accuracy);
            connection.print(&serde_json::json!({ "report": report.display().to_string(), "accuracy": accuracy, "threshold": ontology_eval::PASS_THRESHOLD, "passed": passed }))?;
            if !passed {
                return Err(format!("gate failed: {:.1}% < 50%", accuracy * 100.0).into());
            }
            Ok(())
        }
    }
}

fn read_answer_file(path: &std::path::Path) -> CliResult<Vec<(String, Vec<String>)>> {
    let text = std::fs::read_to_string(path)?;
    let mut rows = Vec::new();
    for (lineno, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let value: serde_json::Value = serde_json::from_str(line)
            .map_err(|e| format!("{}:{}: {e}", path.display(), lineno + 1))?;
        let id = value
            .get("id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| format!("{}:{}: missing string `id`", path.display(), lineno + 1))?
            .to_owned();
        let answers = if let Some(list) = value.get("answers").and_then(|v| v.as_array()) {
            list.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()
        } else if let Some(single) = value.get("answer").and_then(|v| v.as_str()) {
            vec![single.to_owned()]
        } else {
            Vec::new()
        };
        rows.push((id, answers));
    }
    Ok(rows)
}

use clap::{CommandFactory, Parser, error::ErrorKind};
use git_weld::{
    DriverOptions, MergeOutcome,
    commands::{self, MergeArgs, Subcommand},
    merge::ConflictLabels,
    run_driver,
};
use std::{path::Path, process::ExitCode};

#[derive(Parser)]
#[command(
    version,
    args_conflicts_with_subcommands = true,
    about = "Semantic Git merge driver: merges by lines, then lets a System One model \
             resolve each remaining conflict chunk by chunk"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Subcommand>,

    #[command(flatten)]
    merge: MergeArgs,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let env = |key: &str| std::env::var(key).ok();
    if let Some(command) = cli.command {
        return match commands::run(
            command,
            &env,
            Path::new("."),
            &mut std::io::stdout(),
            &mut std::io::stderr(),
        ) {
            Ok(code) => code,
            Err(error) => {
                eprintln!("git-weld: {error:#}");
                ExitCode::from(2)
            }
        };
    }

    let merge = cli.merge;
    let (Some(base), Some(ours), Some(theirs), Some(path)) =
        (merge.base, merge.ours, merge.theirs, merge.path)
    else {
        Cli::command()
            .error(
                ErrorKind::MissingRequiredArgument,
                "the following required arguments were not provided: --base, --ours, --theirs, --path",
            )
            .exit();
    };
    let options = DriverOptions {
        base: &base,
        ours: &ours,
        theirs: &theirs,
        path: &path,
        provider: &merge.provider,
        timeout: merge.timeout,
        no_cache: merge.no_cache,
        marker_size: merge.marker_size,
        threshold: merge.threshold,
        dry_run: merge.dry_run,
        labels: ConflictLabels {
            base: &merge.base_label,
            ours: &merge.ours_label,
            theirs: &merge.theirs_label,
        },
        log_path: merge.log_path.as_deref(),
        log_max_bytes: (merge.log_max_bytes > 0).then_some(merge.log_max_bytes),
    };
    match run_driver(&options, &env, Path::new("."), &mut std::io::stderr()) {
        Ok(MergeOutcome::Resolved) => ExitCode::SUCCESS,
        Ok(MergeOutcome::ManualResolution) => ExitCode::from(1),
        Err(error) => {
            eprintln!("git-weld: {error:#}");
            ExitCode::from(2)
        }
    }
}

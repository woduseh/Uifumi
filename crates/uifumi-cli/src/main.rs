mod mcp;
mod serve;

use clap::{Parser, Subcommand};
use std::{collections::BTreeMap, path::PathBuf, process::ExitCode};
use uifumi_core::{
    diagnose::diagnose_workspace,
    diff::{diff_targets, format_diff_report_text},
    simulate::{simulate_workspace, SimulateRequest},
    uimori::{push_to_uimori, UimoriPushRequest},
    workspace::{init_workspace, pack_from_dir, unpack_to_dir, ArtifactKind},
};

#[derive(Parser)]
#[command(name = "uifumi", about = "Uifumi — RisuAI 아티팩트 해체·제본·진단 CLI 및 MCP 서버")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    Unpack {
        input: PathBuf,
        target_dir: PathBuf,
    },
    Pack {
        workspace_dir: PathBuf,
        output: PathBuf,
    },
    Init {
        workspace_dir: PathBuf,
        #[arg(long, default_value = "charx")]
        kind: String,
        #[arg(long, default_value = "새 작품")]
        name: String,
    },
    Diagnose {
        workspace_dir: PathBuf,
        #[arg(long)]
        json: bool,
    },
    Simulate {
        workspace_dir: PathBuf,
        #[arg(long, default_value = "")]
        message: String,
        #[arg(long, default_value = "editdisplay")]
        mode: String,
        #[arg(long)]
        json: bool,
    },
    Diff {
        left: PathBuf,
        right: PathBuf,
        #[arg(long)]
        json: bool,
    },
    PushUimori {
        workspace_dir: PathBuf,
        #[arg(long, default_value = "http://127.0.0.1:4310")]
        url: String,
        #[arg(long, default_value = "UIMORI_ACCESS_TOKEN")]
        token_env: String,
        #[arg(long)]
        no_chat: bool,
    },
    Mcp,
    Serve {
        #[arg(long, default_value_t = 4320)]
        port: u16,
    },
}

fn parse_kind(raw: &str) -> Result<ArtifactKind, String> {
    match raw.to_ascii_lowercase().as_str() {
        "charx" => Ok(ArtifactKind::Charx),
        "risum" => Ok(ArtifactKind::Risum),
        "risup" => Ok(ArtifactKind::Risup),
        _ => Err(format!(
            "지원하지 않는 공방 종류입니다: {raw} (charx | risum | risup)"
        )),
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let res: Result<(), String> = match cli.command {
        Commands::Unpack { input, target_dir } => unpack_to_dir(&input, &target_dir)
            .map(|summary| {
                println!("{}", serde_json::to_string_pretty(&summary).unwrap());
            })
            .map_err(|e| e.to_string()),
        Commands::Pack {
            workspace_dir,
            output,
        } => pack_from_dir(&workspace_dir, &output)
            .map(|report| {
                println!("{}", serde_json::to_string_pretty(&report).unwrap());
            })
            .map_err(|e| e.to_string()),
        Commands::Init {
            workspace_dir,
            kind,
            name,
        } => parse_kind(&kind).and_then(|k| {
            init_workspace(&workspace_dir, k, &name)
                .map(|doc| {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&uifumi_core::workspace::summarize(&doc))
                            .unwrap()
                    );
                })
                .map_err(|e| e.to_string())
        }),
        Commands::Diagnose {
            workspace_dir,
            json,
        } => diagnose_workspace(&workspace_dir)
            .map(|report| {
                if json {
                    println!("{}", serde_json::to_string_pretty(&report).unwrap());
                } else {
                    println!(
                        "진단 완료: 오류 {}건, 경고 {}건",
                        report.error_count, report.warning_count
                    );
                    for f in &report.findings {
                        println!(
                            "  [{:?}] {}:{}:{} ({}) {}",
                            f.severity, f.file, f.line, f.column, f.code, f.message
                        );
                    }
                }
            })
            .map_err(|e| e.to_string()),
        Commands::Simulate {
            workspace_dir,
            message,
            mode,
            json,
        } => {
            let req = SimulateRequest {
                message,
                mode,
                user_name: "User".into(),
                variables: BTreeMap::new(),
                toggles: BTreeMap::new(),
                input_text: None,
            };
            simulate_workspace(&workspace_dir, &req)
                .map(|out| {
                    if json {
                        println!("{}", serde_json::to_string_pretty(&out).unwrap());
                    } else {
                        println!(
                            "활성 로어 {}건 / 추정 토큰 {}",
                            out.active_lore.len(),
                            out.estimated_tokens
                        );
                        println!("{}", out.after_regex);
                    }
                })
                .map_err(|e| e.to_string())
        }
        Commands::Diff { left, right, json } => diff_targets(&left, &right)
            .map(|report| {
                if json {
                    println!("{}", serde_json::to_string_pretty(&report).unwrap());
                } else {
                    println!("{}", format_diff_report_text(&report));
                }
            })
            .map_err(|e| e.to_string()),
        Commands::PushUimori {
            workspace_dir,
            url,
            token_env,
            no_chat,
        } => {
            let token = std::env::var(&token_env).ok().filter(|s| !s.trim().is_empty());
            push_to_uimori(
                &workspace_dir,
                &UimoriPushRequest {
                    base_url: url,
                    access_token: token,
                    create_chat: !no_chat,
                },
            )
            .map(|out| {
                println!("{}", serde_json::to_string_pretty(&out).unwrap());
            })
            .map_err(|e| e.to_string())
        }
        Commands::Mcp => mcp::run_stdio_server().map_err(|e| e.to_string()),
        Commands::Serve { port } => serve::run_http_bridge(port).map_err(|e| e.to_string()),
    };

    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("오류: {err}");
            ExitCode::FAILURE
        }
    }
}

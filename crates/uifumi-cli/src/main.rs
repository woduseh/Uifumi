mod mcp;
mod serve;

use clap::{Parser, Subcommand};
use std::{collections::BTreeMap, fs, path::PathBuf, process::ExitCode};
use uifumi_core::{
    diagnose::diagnose_workspace,
    diff::{diff_targets, format_diff_report_text},
    doctor::{
        format_roundtrip_report_text, verify_archive_roundtrip, verify_workspace_roundtrip,
        RoundtripReport,
    },
    refactor::rename_workspace_variable,
    simulate::{simulate_workspace, SimulateRequest},
    uimori::{
        list_uimori_library, pull_from_uimori, push_to_uimori, UimoriPullRequest, UimoriPushRequest,
    },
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
    Doctor {
        targets: Vec<PathBuf>,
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
        lua_event: Option<String>,
        #[arg(long)]
        no_lua: bool,
        #[arg(long)]
        json: bool,
    },
    RenameVar {
        workspace_dir: PathBuf,
        old_name: String,
        new_name: String,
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
    ListUimori {
        #[arg(long, default_value = "http://127.0.0.1:4310")]
        url: String,
        #[arg(long, default_value = "UIMORI_ACCESS_TOKEN")]
        token_env: String,
    },
    PullUimori {
        target_dir: PathBuf,
        #[arg(long)]
        id: String,
        #[arg(long, default_value = "content")]
        kind: String,
        #[arg(long, default_value = "http://127.0.0.1:4310")]
        url: String,
        #[arg(long, default_value = "UIMORI_ACCESS_TOKEN")]
        token_env: String,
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

fn collect_doctor_targets(raw_targets: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for p in raw_targets {
        if p.is_dir() {
            if p.join("uifumi.yaml").exists() {
                out.push(p.clone());
            } else if let Ok(entries) = fs::read_dir(p) {
                for entry in entries.filter_map(|e| e.ok()) {
                    let child = entry.path();
                    if child.is_file() {
                        let ext = child
                            .extension()
                            .and_then(|s| s.to_str())
                            .unwrap_or("")
                            .to_ascii_lowercase();
                        if matches!(ext.as_str(), "charx" | "risum" | "risup" | "png" | "json") {
                            out.push(child);
                        }
                    }
                }
            }
        } else {
            out.push(p.clone());
        }
    }
    out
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
        Commands::Doctor { targets, json } => {
            let expanded = collect_doctor_targets(&targets);
            if expanded.is_empty() {
                Err("검증할 아카이브 또는 공방 폴더를 지정해 주세요.".into())
            } else {
                let mut reports: Vec<RoundtripReport> = Vec::new();
                let mut any_failed = false;
                for p in expanded {
                    let r = if p.is_dir() {
                        verify_workspace_roundtrip(&p)
                    } else {
                        verify_archive_roundtrip(&p)
                    };
                    match r {
                        Ok(rep) => {
                            if !rep.ok {
                                any_failed = true;
                            }
                            reports.push(rep);
                        }
                        Err(err) => {
                            any_failed = true;
                            eprintln!("[ERROR] {}: {err}", p.display());
                        }
                    }
                }
                if json {
                    println!("{}", serde_json::to_string_pretty(&reports).unwrap());
                } else {
                    for rep in &reports {
                        print!("{}", format_roundtrip_report_text(rep));
                    }
                }
                if any_failed {
                    Err("일부 대상에서 무손실 왕복 드리프트가 발견되었습니다.".into())
                } else {
                    Ok(())
                }
            }
        }
        Commands::Simulate {
            workspace_dir,
            message,
            mode,
            lua_event,
            no_lua,
            json,
        } => {
            let req = SimulateRequest {
                message,
                mode,
                user_name: "User".into(),
                variables: BTreeMap::new(),
                toggles: BTreeMap::new(),
                input_text: None,
                run_lua: !no_lua,
                lua_event,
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
                        if let Some(ref err) = out.lua_error {
                            println!("[Lua 오류] {err}");
                        }
                        for line in &out.lua_logs {
                            println!("[Lua] {line}");
                        }
                        println!("{}", out.after_regex);
                    }
                })
                .map_err(|e| e.to_string())
        }
        Commands::RenameVar {
            workspace_dir,
            old_name,
            new_name,
        } => rename_workspace_variable(&workspace_dir, &old_name, &new_name)
            .map(|report| {
                println!("{}", serde_json::to_string_pretty(&report).unwrap());
            })
            .map_err(|e| e.to_string()),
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
        Commands::ListUimori { url, token_env } => {
            let token = std::env::var(&token_env).ok().filter(|s| !s.trim().is_empty());
            list_uimori_library(&url, token.as_deref())
                .map(|items| {
                    println!("{}", serde_json::to_string_pretty(&items).unwrap());
                })
                .map_err(|e| e.to_string())
        }
        Commands::PullUimori {
            target_dir,
            id,
            kind,
            url,
            token_env,
        } => {
            let token = std::env::var(&token_env).ok().filter(|s| !s.trim().is_empty());
            pull_from_uimori(
                &UimoriPullRequest {
                    base_url: url,
                    access_token: token,
                    resource_kind: kind,
                    target_id: id,
                },
                &target_dir,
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

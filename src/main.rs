mod codex;
mod copilot;
mod display;

use std::process;

fn main() {
    let mut results: Vec<display::ProviderResult> = Vec::new();
    let mut any_configured = false;

    match codex::fetch_usage() {
        Ok(usage) => {
            any_configured = true;
            results.push(display::ProviderResult::Codex(usage));
        }
        Err(codex::CodexError::NotConfigured(msg)) => {
            results.push(display::ProviderResult::CodexUnavailable(msg));
        }
        Err(codex::CodexError::Api(msg)) => {
            any_configured = true;
            results.push(display::ProviderResult::CodexError(msg));
        }
    }

    match copilot::fetch_usage() {
        Ok(usage) => {
            any_configured = true;
            results.push(display::ProviderResult::Copilot(usage));
        }
        Err(copilot::CopilotError::NotConfigured(msg)) => {
            results.push(display::ProviderResult::CopilotUnavailable(msg));
        }
        Err(copilot::CopilotError::Api(msg)) => {
            any_configured = true;
            results.push(display::ProviderResult::CopilotError(msg));
        }
    }

    if !any_configured {
        eprintln!("No AI providers configured.");
        eprintln!();
        eprintln!("  ChatGPT/Codex: run `codex login` to authenticate");
        eprintln!("  GitHub Copilot: run `gh auth login` or set GITHUB_TOKEN");
        process::exit(1);
    }

    display::print_results(&results);
}

//! Cells of a notebook — subcommand `pnex-flow-runtime --notebook-cells <request.json>`
//! (notebooks.md §3.1). Same contract as `--test-function`: the request is a file (a
//! list of `CellCode`), the answer **one JSON line** `CellEval`, an error of the code
//! included. It builds plans and reads no row.

use std::process::ExitCode;

use pnex_core::notebook::starlark_api::{CellCode, CellEval};

/// For all the cells: they only describe, a longer one is a loop gone wrong.
const TIMEOUT_MS: u64 = 5_000;

pub async fn run(request_path: &str) -> ExitCode {
    match eval(request_path).await {
        Ok(out) => {
            println!("{}", serde_json::to_string(&out).unwrap_or_default());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("notebook-cells: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn eval(request_path: &str) -> Result<CellEval, String> {
    let raw = std::fs::read_to_string(request_path).map_err(|e| e.to_string())?;
    let cells: Vec<CellCode> = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
    tokio::task::spawn_blocking(move || {
        pnex_core::starlark_isolated::eval_cells(&cells, TIMEOUT_MS)
    })
    .await
    .map_err(|e| e.to_string())?
}

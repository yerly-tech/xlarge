//! The crisis centre (spec 126): one screen of what is wrong now — plans
//! whose drill is overdue, incidents not closed, instruments in use out of
//! calibration, products at or below their reorder point — each read through
//! its module's door where the workspace has it, coloured by the owner's
//! thresholds; a figure that cannot be read leaves a line saying so and the
//! rest is shown. Its one row is rewritten by the minute's job when the
//! figures change, so a screen following it reads again.

use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::model::{Board, Figure, Thresholds};

/// The board's one record.
pub const BOARD: &str = "the";

/// Every figure the board can show: its id, its word, the module it is read
/// from (none: this module's own), and the screen it opens.
pub const FIGURES: &[(&str, &str, Option<&str>, &str)] = &[
    (
        "overdue_drills",
        "emergency.figure.overdue_drills",
        None,
        "screen:emergency.plans",
    ),
    (
        "open_incidents",
        "emergency.figure.open_incidents",
        Some("ohs"),
        "screen:ohs.incidents",
    ),
    (
        "out_of_calibration",
        "emergency.figure.out_of_calibration",
        Some("calibration"),
        "screen:calibration.list",
    ),
    (
        "below_reorder_point",
        "emergency.figure.below_reorder_point",
        Some("stock"),
        "screen:stock.list",
    ),
];

/// The owner's thresholds, by figure; none set reads as zero (1080).
async fn thresholds(handle: &Handle) -> Result<Vec<(String, i64, i64)>> {
    let mut found = handle
        .conn()
        .query("SELECT record::id(id) AS figure, amber, red FROM crisis_threshold")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            Some((
                row["figure"].as_str()?.to_string(),
                row["amber"].as_i64().unwrap_or(0),
                row["red"].as_i64().unwrap_or(0),
            ))
        })
        .collect())
}

/// A figure's colour: red at or past its red count, amber at or past its
/// amber, clear otherwise; a threshold of zero colours nothing.
pub fn tone(count: Option<i64>, amber: i64, red: i64) -> String {
    match count {
        None => "failed".into(),
        Some(count) if red > 0 && count >= red => "red".into(),
        Some(count) if amber > 0 && count >= amber => "amber".into(),
        Some(_) => "clear".into(),
    }
}

/// The board from what each figure read, a figure that failed shown as one.
pub fn board_of(read: Vec<(&'static str, Result<i64>)>, set: &[(String, i64, i64)]) -> Board {
    let figures: Vec<Figure> = read
        .into_iter()
        .map(|(id, counted)| {
            let (label, screen) = FIGURES
                .iter()
                .find(|(key, ..)| *key == id)
                .map_or((id, None), |(_, label, _, screen)| (*label, Some(*screen)));
            let (amber, red) = set
                .iter()
                .find(|(figure, ..)| figure == id)
                .map_or((0, 0), |(_, amber, red)| (*amber, *red));
            let count = match counted {
                Ok(count) => Some(count),
                Err(err) => {
                    tracing::warn!(figure = id, code = %err.code, "a crisis figure could not be read");
                    None
                }
            };
            Figure {
                id: id.to_string(),
                label: label.to_string(),
                tone: tone(count, amber, red),
                count,
                amber,
                red,
                screen: screen.map(str::to_string),
            }
        })
        .collect();
    Board {
        id: BOARD.into(),
        reds: figures.iter().filter(|one| one.tone == "red").count(),
        ambers: figures.iter().filter(|one| one.tone == "amber").count(),
        failed: figures.iter().filter(|one| one.tone == "failed").count(),
        figures,
    }
}

async fn overdue_drills(handle: &Handle, today: &str) -> Result<i64> {
    let mut found = handle
        .conn()
        .query(
            "SELECT count() AS n FROM emergency_plan
                 WHERE active = true AND due_on < $today GROUP ALL",
        )
        .bind(("today", today.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    Ok(rows.first().and_then(|row| row["n"].as_i64()).unwrap_or(0))
}

/// What each figure the workspace has counts now: this module's own, and
/// each other module's through its door where the workspace has it.
pub async fn read(ctx: &Ctx) -> Vec<(&'static str, Result<i64>)> {
    let handle = ctx.handle();
    let today = ctx.today().date.format("%Y-%m-%d").to_string();
    let mut read: Vec<(&'static str, Result<i64>)> =
        vec![("overdue_drills", overdue_drills(handle, &today).await)];
    if ctx.workspace_has("ohs") {
        read.push((
            "open_incidents",
            xlarge_module_ohs::published::open_incidents(handle).await,
        ));
    }
    if ctx.workspace_has("calibration") {
        read.push((
            "out_of_calibration",
            xlarge_module_calibration::published::out_of_calibration(handle, &today).await,
        ));
    }
    if ctx.workspace_has("stock") {
        read.push((
            "below_reorder_point",
            xlarge_module_stock::published::below_reorder_point(handle).await,
        ));
    }
    read
}

/// The crisis centre now.
pub async fn board(ctx: &Ctx) -> Result<Board> {
    let set = thresholds(ctx.handle()).await?;
    Ok(board_of(read(ctx).await, &set))
}

/// A figure's amber and red counts, set in place, one row a figure (1074):
/// the owner's alone.
pub async fn set_thresholds(ctx: &Ctx, input: Thresholds) -> Result<Board> {
    if !ctx.administers_workspace() {
        return Err(AppError::forbidden("emergency.owner_sets_this"));
    }
    if !FIGURES.iter().any(|(key, ..)| *key == input.figure) {
        return Err(AppError::new("emergency.no_such_figure").on_field("figure"));
    }
    if input.amber < 0 || input.red < 0 || (input.red > 0 && input.amber > input.red) {
        return Err(AppError::new("emergency.bad_thresholds").on_field("red"));
    }
    ctx.handle()
        .guarded(
            "UPSERT type::record('crisis_threshold', $figure) SET amber = $amber, red = $red,
                 version = (version ?? 0) + 1;",
        )
        .bind("figure", &input.figure)
        .bind("amber", input.amber)
        .bind("red", input.red)
        .run()
        .await?;
    board(ctx).await
}

/// The minute's job: the board's row rewritten when its figures changed,
/// so a screen following it is told and reads again. Answers whether it
/// changed.
pub async fn watch(ctx: &Ctx) -> Result<bool> {
    let now = board(ctx).await?;
    let figures = serde_json::to_string(
        &now.figures
            .iter()
            .map(|one| (one.id.as_str(), one.count, one.tone.as_str()))
            .collect::<Vec<_>>(),
    )
    .map_err(|_| AppError::internal("emergency.bad_board"))?;
    let committed = ctx
        .handle()
        .guarded(
            "LET $was = (SELECT VALUE figures FROM type::record('crisis_board', $board));
             IF array::len($was) = 0 OR $was[0] != $figures {
                 UPSERT type::record('crisis_board', $board) SET figures = $figures;
             };
             RETURN array::len($was) = 0 OR $was[0] != $figures;",
        )
        .bind("board", BOARD)
        .bind("figures", figures)
        .run()
        .await;
    let mut committed = committed?;
    committed
        .answer::<Option<bool>>()
        .map(|changed| changed.unwrap_or(false))
}

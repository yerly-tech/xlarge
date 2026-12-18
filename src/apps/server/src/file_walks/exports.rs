//! Screens taken away as a file: the ceiling an export stops at, the columns it carries, its three shapes, who may take one, and the printed page footer.
#![cfg(test)]

use crate::walk_helpers::*;

/// An export walks every page, and stops at a ceiling. A file that stopped
/// there used to look exactly like one holding the whole register — same
/// columns, same footer, half the rows — and reconciling against it finds
/// the missing half only by accident.
#[tokio::test]
async fn a_file_that_holds_less_than_the_list_says_so_on_its_face() {
    let server = ready().await;
    let owner = server.owner().await;

    // More than one page, and more than this build's ceiling.
    for n in 0..=xlarge_platform::page::MAX_LIMIT {
        let (status, made) = server
            .post(
                serde_json::json!({
                    "surfaceId": "", "action": "departments.create",
                    "context": { "code": format!("D{n:04}"), "name": format!("Department {n}") }
                }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{made}");
    }

    let (status, text) = server
        .send(
            Request::builder()
                .uri("/api/v1/export/departments.list?shape=csv")
                .header("authorization", format!("Bearer {owner}"))
                .body(Body::empty())
                .expect("a request"),
        )
        .await;
    assert_eq!(status, 200, "{text}");
    let lines: Vec<&str> = text.lines().collect();
    // A page of rows is already past this build's ceiling, so the file is
    // one page: a header, those rows, and the line that says there are more.
    let held = xlarge_platform::page::MAX_LIMIT as usize;
    assert!(held >= MOST_ROWS, "the ceiling is not reached in one page");
    assert_eq!(
        lines.len(),
        held + 2,
        "a header, one page of rows, and one line saying the list went on"
    );
    assert_eq!(
        lines.last().copied(),
        Some(format!("… {held}+").as_str()),
        "the file stopped short of the list and said nothing"
    );

    // A list that fits says nothing of the sort.
    let (status, text) = server
        .send(
            Request::builder()
                .uri("/api/v1/export/partners.list?shape=csv")
                .header("authorization", format!("Bearer {owner}"))
                .body(Body::empty())
                .expect("a request"),
        )
        .await;
    assert_eq!(status, 200, "{text}");
    assert!(
        !text.contains('…'),
        "a whole list said it had been cut short: {text}"
    );
}

/// What kind of value a column holds is the screen's own declaration, and
/// it has to reach the file: a spreadsheet writes a number as a number so a
/// total adds up, and a printed page puts it to the right. It was dropped
/// on the way, so every quantity and every amount in this build left as
/// text.
#[test]
fn a_column_a_screen_calls_a_number_is_a_number_in_the_file() {
    let mut numbers = 0;
    for (surface, text) in modules::surfaces() {
        let def = SurfaceDef::parse(text).expect("a surface");
        let built = columns_of(&def, |code| code.to_string());
        let declared: Vec<(String, bool)> = def
            .components
            .iter()
            .filter(|component| component.component_type == "Table")
            .filter_map(|component| component.properties.get("columns"))
            .filter_map(|value| value.as_array())
            .flatten()
            .filter_map(|column| {
                let column = column.as_table()?;
                let field = column.get("field")?.as_str()?.to_string();
                let format = column
                    .get("format")
                    .and_then(|value| value.as_str())
                    .unwrap_or(xlarge_catalog::format::TEXT);
                Some((
                    field,
                    matches!(
                        format,
                        xlarge_catalog::format::NUMBER
                            | xlarge_catalog::format::DECIMAL
                            | xlarge_catalog::format::MONEY
                    ),
                ))
            })
            .collect();
        assert_eq!(declared.len(), built.len(), "{surface}");
        for ((field, is_a_number), column) in declared.iter().zip(built.iter()) {
            assert_eq!(&column.field, field, "{surface}");
            assert_eq!(
                column.numeric,
                *is_a_number,
                "{surface}: the column `{field}` is declared {}, and the file was told \
                 otherwise",
                if *is_a_number { "a number" } else { "text" }
            );
            if *is_a_number {
                numbers += 1;
            }
        }
    }
    assert!(
        numbers > 0,
        "no screen in this build declares a number, so this test proves nothing"
    );
}

#[tokio::test]
async fn a_screen_can_be_taken_away_as_a_file_in_three_shapes() {
    let server = ready().await;
    let token = server.owner().await;

    for name in ["Globex", "Acme, Kimya"] {
        let (status, _) = server
            .post(
                serde_json::json!({
                    "surfaceId": "",
                    "action": "partners.create",
                    "context": { "name": name }
                }),
                Some(&token),
            )
            .await;
        assert_eq!(status, 200);
    }

    // A comma-separated file, with the screen's own columns and the labels
    // in the language that was asked for.
    let response = server
        .send(
            Request::builder()
                .uri("/api/v1/export/partners.list?shape=csv&language=tr")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .expect("a request"),
        )
        .await;
    assert_eq!(response.0, 200);
    let text = response.1;
    assert!(text.starts_with("Kod,Unvan"), "{text}");
    assert!(text.contains("\"Acme, Kimya\""), "{text}");
    assert!(text.contains("Globex"), "{text}");

    // A spreadsheet and a printed page, from the same table.
    for (shape, magic) in [("xlsx", "PK"), ("pdf", "%PDF-")] {
        let response = server
            .router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/v1/export/partners.list?shape={shape}"))
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .expect("a request"),
            )
            .await
            .expect("a response");
        assert_eq!(response.status().as_u16(), 200, "{shape}");
        let disposition = response
            .headers()
            .get("content-disposition")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        assert!(
            disposition.contains(&format!("partners-list.{shape}")),
            "{disposition}"
        );
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 22)
            .await
            .expect("a body");
        assert!(
            bytes.starts_with(magic.as_bytes()),
            "{shape}: not really a {shape}"
        );
    }
}

#[tokio::test]
async fn taking_a_screen_away_needs_the_same_permission_as_looking_at_it() {
    let server = ready().await;
    let staff = server.joins(Role::Staff).await;

    // Staff may read partners, so they may take the list away.
    let (status, _) = server
        .get("/api/v1/export/partners.list?shape=csv", Some(&staff))
        .await;
    assert_eq!(status, 200);

    // They may not read who is here, so they may not take that away either.
    let (status, _) = server
        .get("/api/v1/export/identity.people?shape=csv", Some(&staff))
        .await;
    assert_eq!(status, 403);

    // And a stranger takes nothing at all.
    let (status, _) = server.get("/api/v1/export/partners.list", None).await;
    assert_eq!(status, 401);
}

#[tokio::test]
async fn a_screen_with_nothing_to_read_cannot_be_taken_away() {
    let server = ready().await;
    let token = server.owner().await;
    let (status, body) = server
        .get("/api/v1/export/auth.sign-in?shape=csv", Some(&token))
        .await;
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["code"], "report.nothing_to_export");
}

/// A printed page says whose it is before anything else, and still prints
/// when the workspace's name cannot be read (spec 010).
#[test]
fn a_printed_page_names_the_workspace_it_came_from() {
    assert_eq!(
        footer(
            Some("Acme Lab"),
            "Test report",
            "a@example.com",
            "2026-09-29 02:00"
        ),
        "Acme Lab \u{b7} Test report \u{b7} a@example.com \u{b7} 2026-09-29 02:00"
    );
    assert_eq!(
        footer(None, "Test report", "a@example.com", "2026-09-29 02:00"),
        "Test report \u{b7} a@example.com \u{b7} 2026-09-29 02:00"
    );
    assert_eq!(
        footer(Some("  "), "T", "a", "w"),
        "T \u{b7} a \u{b7} w",
        "a blank name is no name"
    );
}

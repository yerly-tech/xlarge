//! A waiting order is taken back or cancelled by whoever may change it, and its
//! request ends with it: in the order's own write, and by no other road.

use serde_json::{Value, json};
use xlarge_module_purchase::model::Order;
use xlarge_module_purchase::{actions, orders};
use xlarge_platform::approval::{self, Outcome};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::Registry;

use super::rules::{World, acting_as, an_order, at, decide, ready, step_of};

const WAYS: [(&str, &str, &str); 2] = [
    ("purchase.withdraw", "draft", "taken_back"),
    ("purchase.cancel", "cancelled", "cancelled"),
];

struct Desk {
    world: World,
    registry: Registry,
    colleague: Ctx,
}

async fn desk() -> Result<Desk> {
    let world = ready().await?;
    let colleague = joins(&world, "colleague@example.com", Role::Operator).await?;
    let mut registry = Registry::new();
    registry.add(actions::definitions())?;
    registry.about(actions::SUBJECTS)?;
    registry.say_write_companies(&actions::COMPANIES)?;
    Ok(Desk {
        world,
        registry,
        colleague,
    })
}

async fn joins(world: &World, email: &str, role: Role) -> Result<Ctx> {
    identity::create_user(
        &world.handle,
        NewUser {
            email: email.into(),
            name: email.into(),
            role,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    acting_as(&world.db, &world.handle, email).await
}

impl Desk {
    async fn rows(&self, sql: &str) -> Result<Vec<Value>> {
        let mut found = self.world.handle.conn().query(sql).await?;
        found.take(0).map_err(AppError::from)
    }

    async fn done(&self, sql: &str) -> Result<()> {
        self.world.handle.conn().query(sql).await?.check()?;
        Ok(())
    }

    /// The steps every order is decided by.
    async fn steps(&self, roles: &str) -> Result<()> {
        self.done(&format!(
            "UPDATE approval_policy SET steps = {roles}, version += 1
             WHERE subject = 'purchase.order'"
        ))
        .await
    }

    /// An order the buyer sent, and the request it waits on.
    async fn waiting(&self) -> Result<(Order, String)> {
        let draft = an_order(&self.world, "2", "KG", "25").await?;
        let sent = orders::submit(&self.world.buyer, at(&draft)).await?;
        assert_eq!(sent.row.state, "waiting");
        let request = sent.row.request.clone().expect("a request");
        Ok((sent, request))
    }

    async fn press(&self, who: &Ctx, action: &str, order: &Order) -> Result<Value> {
        let input = json!({ "id": order.row.id, "version": order.row.version });
        self.registry.call(who, action, input).await
    }

    async fn order(&self, id: &str) -> Result<Order> {
        orders::get(&self.world.handle, id).await
    }

    async fn request_state(&self, request: &str) -> Result<Value> {
        let sql = format!("SELECT VALUE state FROM approval_request:⟨{request}⟩");
        Ok(self.rows(&sql).await?.remove(0))
    }

    /// Who was told of it, each as an address and the notice's code.
    async fn told(&self) -> Result<Vec<String>> {
        let rows = self
            .rows(
                "SELECT VALUE type::record('app_user', user).email + ' ' + code
                 FROM notification WHERE string::starts_with(code, 'approvals.notice.')",
            )
            .await?;
        let mut told: Vec<String> = rows
            .iter()
            .map(|row| row.as_str().expect("text").replace("@example.com", ""))
            .collect();
        told.sort();
        Ok(told)
    }
}

/// **A second buyer does both, and where only the owner decides so does a
/// manager.** The request says what became of the order and who did it, its
/// own entry in the chain too, and everybody it concerns is told once.
#[tokio::test]
async fn whoever_may_change_the_order_takes_it_back_and_its_request_ends() -> Result<()> {
    for (action, state, how) in WAYS {
        for by_a_manager in [false, true] {
            let desk = desk().await?;
            if by_a_manager {
                desk.steps("['owner']").await?;
            }
            let who = if by_a_manager {
                &desk.world.manager
            } else {
                &desk.colleague
            };
            let (sent, request) = desk.waiting().await?;
            desk.press(who, action, &sent).await?;

            let order = desk.order(&sent.row.id).await?;
            assert_eq!(order.row.state, state);
            assert_eq!(desk.request_state(&request).await?, "rejected");
            let steps = desk
                .rows(
                    "SELECT decision, taken_back_as, record::id(decided_by) AS by,
                         <string> taken_back AS record FROM approval_step",
                )
                .await?;
            assert_eq!(steps.len(), 1);
            assert_eq!(steps[0]["decision"], "rejected");
            assert_eq!(steps[0]["taken_back_as"], how);
            assert_eq!(steps[0]["by"], who.actor());
            let record = steps[0]["record"].as_str().expect("the order");
            assert!(record.contains(&sent.row.id), "{record}");

            let entries = desk
                .rows(&format!(
                    "SELECT actor, subject_kind, subject_id, after FROM audit
                     WHERE action = 'approvals.{how}'"
                ))
                .await?;
            assert_eq!(entries.len(), 1, "{entries:?}");
            assert_eq!(entries[0]["actor"], who.actor());
            assert_eq!(entries[0]["subject_kind"], "approval_request");
            assert_eq!(entries[0]["subject_id"], request);
            assert_eq!(entries[0]["after"]["about"], sent.row.id);

            let notice = format!("approvals.notice.{how}");
            let waited_for = if by_a_manager {
                vec!["boss", "buyer"]
            } else {
                vec!["boss", "buyer", "manager"]
            };
            let expected: Vec<String> = waited_for
                .iter()
                .map(|one| format!("{one} {notice}"))
                .collect();
            assert_eq!(desk.told().await?, expected);

            // The one who asked reads it on their own list.
            let mut mine = Registry::new();
            mine.add(approval::definitions(&[]))?;
            let listed = mine
                .call(&desk.world.buyer, "approvals.mine", json!({}))
                .await?;
            assert_eq!(listed["rows"][0]["state"], how, "{listed}");
            assert_eq!(
                listed["rows"][0]["takenBackBy"],
                if by_a_manager {
                    "manager@example.com"
                } else {
                    "colleague@example.com"
                }
            );
        }
    }
    Ok(())
}

/// Whoever asked and takes the order back is not told of their own act.
#[tokio::test]
async fn the_one_who_asked_is_not_told_what_they_did() -> Result<()> {
    let desk = desk().await?;
    let (sent, _) = desk.waiting().await?;
    desk.press(&desk.world.buyer, "purchase.withdraw", &sent)
        .await?;
    assert_eq!(
        desk.told().await?,
        [
            "boss approvals.notice.taken_back",
            "manager approvals.notice.taken_back"
        ]
    );
    Ok(())
}

/// **Somebody who may only read the order is refused**, and nothing moves. The
/// database refuses them too, whatever wrote to it.
#[tokio::test]
async fn a_reader_takes_nothing_back() -> Result<()> {
    let desk = desk().await?;
    let reader = acting_as(&desk.world.db, &desk.world.handle, "staff@example.com").await?;
    let (sent, request) = desk.waiting().await?;
    for (action, state, how) in WAYS {
        let refused = desk.press(&reader, action, &sent).await.expect_err(action);
        assert_eq!(refused.code, "action.not_allowed");
        let refused = desk
            .done(&leaves(&sent, &request, reader.actor(), state, how))
            .await
            .expect_err("a reader in the database");
        assert_eq!(refused.code, "approvals.cannot_take_back");
    }
    assert_eq!(desk.order(&sent.row.id).await?.row.state, "waiting");
    assert_eq!(desk.request_state(&request).await?, "pending");
    // Given the permission to write beside their role, they may.
    desk.done("UPDATE app_user SET added = ['purchase.write'] WHERE role = 'staff'")
        .await?;
    desk.done(&leaves(
        &sent,
        &request,
        reader.actor(),
        "draft",
        "taken_back",
    ))
    .await?;
    assert_eq!(desk.request_state(&request).await?, "rejected");
    Ok(())
}

/// The order's own write, as the module makes it.
fn leaves(order: &Order, request: &str, by: &str, state: &str, how: &str) -> String {
    format!(
        "UPDATE purchase_order:⟨{}⟩ SET state = '{state}', version += 1,
             taken_back = {{ request: '{request}', by: app_user:⟨{by}⟩, how: '{how}' }}",
        order.row.id
    )
}

/// **No other road opens.** A colleague ends nothing from the card, and a write
/// to the step that says the order was taken back is refused while it waits;
/// so is an order that says it was taken back without leaving its wait.
#[tokio::test]
async fn a_colleague_ends_a_request_by_the_order_alone() -> Result<()> {
    let desk = desk().await?;
    let (sent, request) = desk.waiting().await?;
    let step = step_of(&desk.world.handle, &sent.row.id).await?;
    let me = desk.colleague.actor().to_string();
    let effects = xlarge_module_purchase::approvals::definitions();
    for decision in ["approved", "rejected"] {
        let refused = approval::decide(&desk.colleague, &effects, &step, decision)
            .await
            .expect_err("not theirs to decide");
        assert_eq!(refused.code, "approvals.not_senior_enough", "{decision}");
    }
    let order = format!("purchase_order:⟨{}⟩", sent.row.id);
    let ends = format!(
        "UPDATE approval_step:⟨{step}⟩ SET decision = 'rejected', decided_at = time::now(),
             decided_by = app_user:⟨{me}⟩"
    );
    let approves = ends.replace("'rejected'", "'approved'");
    let stamp = format!("{{ request: '{request}', by: app_user:⟨{me}⟩, how: 'taken_back' }}");
    let says = format!("taken_back = {order}, taken_back_as = 'taken_back'");
    let refused = [
        (ends.clone(), "approvals.not_senior_enough"),
        (format!("{ends}, {says}"), "approvals.not_taken_back"),
        (format!("{approves}, {says}"), "approvals.not_taken_back"),
        (
            format!("{ends}, taken_back_as = 'cancelled'"),
            "approvals.not_taken_back",
        ),
        (
            format!("UPDATE approval_step:⟨{step}⟩ SET {says}"),
            "approvals.not_taken_back",
        ),
        // The mark alone, the order still waiting.
        (
            format!("UPDATE {order} SET taken_back = {stamp}, version += 1"),
            "approvals.not_taken_back",
        ),
        // Another request's mark, or a word the platform does not know.
        (
            leaves(&sent, "another", &me, "draft", "taken_back"),
            "approvals.not_taken_back",
        ),
        (
            leaves(&sent, &request, &me, "draft", "approved"),
            "approvals.not_taken_back",
        ),
        // A yes is not a way back.
        (
            leaves(&sent, &request, &me, "approved", "taken_back"),
            "approvals.not_taken_back",
        ),
    ];
    for (sql, code) in refused {
        let err = desk.done(&sql).await.expect_err(&sql);
        assert_eq!(err.code, code, "{sql}");
        assert_eq!(desk.request_state(&request).await?, "pending");
        assert_eq!(desk.order(&sent.row.id).await?.row.state, "waiting");
    }
    // An order that left its wait in an older write, its request left open: no
    // later write may end the request in its name.
    desk.done(&format!(
        "UPDATE {order} SET state = 'draft', version += 1;"
    ))
    .await?;
    for sql in [
        format!("{ends}, {says}"),
        format!("UPDATE {order} SET taken_back = {stamp}, version += 1"),
    ] {
        let err = desk.done(&sql).await.expect_err(&sql);
        assert_eq!(err.code, "approvals.not_taken_back", "{sql}");
    }
    assert_eq!(desk.request_state(&request).await?, "pending");
    Ok(())
}

/// A request of another company is not theirs to end, whoever they are there.
#[tokio::test]
async fn another_company_ends_nothing() -> Result<()> {
    let desk = desk().await?;
    desk.done("CREATE company:south SET name = 'South'").await?;
    for (who, company) in [
        (desk.world.buyer.actor(), "the"),
        (desk.world.manager.actor(), "the"),
        (desk.colleague.actor(), "south"),
    ] {
        identity::add_company_member(&desk.world.handle, company, who).await?;
    }
    let buyer = acting_as(&desk.world.db, &desk.world.handle, "buyer@example.com").await?;
    let south = acting_as(&desk.world.db, &desk.world.handle, "colleague@example.com").await?;
    let draft = an_order(&desk.world, "2", "KG", "25").await?;
    let sent = orders::submit(&buyer, at(&draft)).await?;
    let request = sent.row.request.clone().expect("a request");
    for (action, state, how) in WAYS {
        let refused = desk.press(&south, action, &sent).await.expect_err(action);
        assert_eq!(refused.code, "purchase.no_such_order");
        let refused = desk
            .done(&leaves(&sent, &request, south.actor(), state, how))
            .await
            .expect_err("another company in the database");
        assert_eq!(refused.code, "approvals.cannot_take_back");
    }
    assert_eq!(desk.request_state(&request).await?, "pending");
    Ok(())
}

/// **At the moment of the last yes one of the two wins.** An order the manager
/// approved is not cancelled by a press made while it waited.
#[tokio::test]
async fn a_yes_and_a_cancel_at_once_leave_one_answer() -> Result<()> {
    let desk = desk().await?;
    for round in 0..6 {
        let (sent, request) = desk.waiting().await?;
        let yes = decide(&desk.world, &desk.world.manager, &sent.row.id);
        let no = orders::cancel(&desk.colleague, at(&sent));
        let (yes, no) = if round % 2 == 0 {
            tokio::join!(yes, no)
        } else {
            let (no, yes) = tokio::join!(no, yes);
            (yes, no)
        };
        let order = desk.order(&sent.row.id).await?;
        let state = desk.request_state(&request).await?;
        match (yes, no) {
            (Ok(outcome), Err(late)) => {
                assert_eq!(outcome, Outcome::Approved);
                assert_eq!(late.code, "purchase.stale");
                assert_eq!(
                    (order.row.state.as_str(), state),
                    ("approved", "approved".into())
                );
            }
            (Err(late), Ok(_)) => {
                assert!(
                    ["approvals.already_resolved", "approvals.decision_is_final"]
                        .contains(&late.code.as_str())
                        || late.code == "no step waiting",
                    "{late:?}"
                );
                assert_eq!(
                    (order.row.state.as_str(), state),
                    ("cancelled", "rejected".into())
                );
            }
            both => panic!("one of the two wins: {both:?}"),
        }
    }
    // One after the other: the yes first, and the press still says "waiting".
    let (sent, _) = desk.waiting().await?;
    decide(&desk.world, &desk.world.manager, &sent.row.id).await?;
    let late = orders::cancel(&desk.colleague, at(&sent))
        .await
        .expect_err("an approved order is not cancelled silently");
    assert_eq!(late.code, "purchase.stale");
    Ok(())
}

/// **Two steps, one of them signed**: the signature stays as it was given, the
/// open step carries the end, and whoever signed is told with the others. Sent
/// again, the order asks anew, from the first step.
#[tokio::test]
async fn a_signature_already_spent_stays_and_the_next_request_asks_anew() -> Result<()> {
    for (action, _, how) in WAYS {
        let desk = desk().await?;
        desk.steps("['manager', 'owner']").await?;
        let (sent, request) = desk.waiting().await?;
        let signed = decide(&desk.world, &desk.world.manager, &sent.row.id).await?;
        assert_eq!(signed, Outcome::StillWaiting { steps_left: 1 });
        desk.press(&desk.colleague, action, &sent).await?;
        let steps = desk
            .rows("SELECT position, decision, taken_back_as ?? '' AS how FROM approval_step ORDER BY position")
            .await?;
        assert_eq!(
            steps,
            [
                json!({ "position": 0, "decision": "approved", "how": "" }),
                json!({ "position": 1, "decision": "rejected", "how": how }),
            ]
        );
        let notice = format!("approvals.notice.{how}");
        let expected = ["boss", "buyer", "manager"].map(|one| format!("{one} {notice}"));
        assert_eq!(desk.told().await?, expected);

        let order = desk.order(&sent.row.id).await?;
        if how == "cancelled" {
            continue;
        }
        assert!(order.row.request.is_none());
        let again = orders::submit(&desk.colleague, at(&order)).await?;
        let next = again.row.request.clone().expect("a new request");
        assert_ne!(next, request);
        assert_eq!(again.needs_role.as_deref(), Some("manager"));
        assert_eq!(desk.request_state(&request).await?, "rejected");
        decide(&desk.world, &desk.world.manager, &order.row.id).await?;
        decide(&desk.world, &desk.world.boss, &order.row.id).await?;
        assert_eq!(desk.order(&order.row.id).await?.row.state, "approved");
        // Taken back a second time, from a request of its own.
    }
    Ok(())
}

/// An order sent before the upgrade, its request with it, is taken back after
/// it; the upgrade may run twice.
#[tokio::test]
async fn an_order_sent_before_the_upgrade_is_taken_back_after_it() -> Result<()> {
    let desk = desk().await?;
    let (sent, request) = desk.waiting().await?;
    desk.done(
        "REMOVE EVENT purchase_order_ends_its_request ON purchase_order;
         REMOVE FIELD taken_back ON purchase_order;
         REMOVE EVENT approval_step_ends_with_its_record ON approval_step;
         REMOVE FIELD taken_back ON approval_step; REMOVE FIELD taken_back_as ON approval_step;
         REMOVE FUNCTION fn::record_taken_back;
         UPDATE _schema_version SET version -= 1 WHERE module IN ['identity', 'purchase']",
    )
    .await?;
    for _ in 0..2 {
        identity::migrate(&desk.world.handle).await?;
        xlarge_module_purchase::migrate(&desk.world.handle).await?;
        xlarge_module_purchase::extend(&desk.world.handle).await?;
    }
    desk.press(&desk.colleague, "purchase.cancel", &sent)
        .await?;
    assert_eq!(desk.request_state(&request).await?, "rejected");
    Ok(())
}

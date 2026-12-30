//! What this module publishes (spec 088): tills, and the sales made over
//! them, from a draft to completed, and reversed.

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef, WriteCompany};
use xlarge_platform::wire::read;

use crate::counter;
use crate::display;
use crate::model::{
    Advancing, ById, Closing, Discounting, GuestDecide, LineGone, NewFloor, NewLine, NewQuickKey,
    NewSale, NewSession, NewTable, NewTill, OfflineQueue, PayAsk, Paying, PinSet, QueuedSale,
    QuickKeyFilter, QuickKeyGone, Reversing, SaleFilter, Sending, SettingCourse, Signing,
    SmsReceipt, Splitting, TableFilter, TicketFilter, TillChange, Tipping, VariantAsk,
};
use crate::offline;
use crate::restaurant;

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "pos.add_till",
        kind: "pos_till",
        id: "id",
    },
    SubjectDef {
        action: "pos.update_till",
        kind: "pos_till",
        id: "id",
    },
    SubjectDef {
        action: "pos.open_sale",
        kind: "pos_sale",
        id: "id",
    },
    SubjectDef {
        action: "pos.add_line",
        kind: "pos_sale",
        id: "id",
    },
    SubjectDef {
        action: "pos.remove_line",
        kind: "pos_sale",
        id: "id",
    },
    SubjectDef {
        action: "pos.complete",
        kind: "pos_sale",
        id: "id",
    },
    SubjectDef {
        action: "pos.reverse",
        kind: "pos_sale",
        id: "id",
    },
    SubjectDef {
        action: "pos.invoice",
        kind: "pos_sale",
        id: "id",
    },
    SubjectDef {
        action: "pos.open_session",
        kind: "pos_till",
        id: "till",
    },
    SubjectDef {
        action: "pos.close_session",
        kind: "pos_session",
        id: "id",
    },
    SubjectDef {
        action: "pos.add_floor",
        kind: "pos_floor",
        id: "id",
    },
    SubjectDef {
        action: "pos.add_table",
        kind: "pos_table",
        id: "id",
    },
    SubjectDef {
        action: "pos.open_table",
        kind: "pos_sale",
        id: "id",
    },
    SubjectDef {
        action: "pos.set_course",
        kind: "pos_sale",
        id: "id",
    },
    SubjectDef {
        action: "pos.tip",
        kind: "pos_sale",
        id: "id",
    },
    SubjectDef {
        action: "pos.send_to_kitchen",
        kind: "pos_sale",
        id: "id",
    },
    SubjectDef {
        action: "pos.advance_ticket",
        kind: "pos_kitchen_ticket",
        id: "id",
    },
    SubjectDef {
        action: "pos.split_bill",
        kind: "pos_sale",
        id: "id",
    },
    SubjectDef {
        action: "pos.accept_guest_order",
        kind: "pos_sale",
        id: "id",
    },
    SubjectDef {
        action: "pos.refuse_guest_order",
        kind: "pos_guest_order",
        id: "id",
    },
    SubjectDef {
        action: "pos.open_kiosk",
        kind: "pos_till",
        id: "id",
    },
    SubjectDef {
        action: "pos.flush_offline",
        kind: "pos_sale",
        id: "id",
    },
    SubjectDef {
        action: "pos.open_pay_link",
        kind: "pos_sale",
        id: "id",
    },
    SubjectDef {
        action: "pos.settle_pay",
        kind: "pos_sale",
        id: "id",
    },
];

#[derive(serde::Deserialize)]
struct TillFilter {
    #[serde(flatten)]
    page: Page,
    purpose: Option<counter::Purpose>,
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "pos.tills",
            permission: "pos.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The tills, each with its shelf",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let ask: TillFilter = read(input)?;
                    xlarge_module_stock::published::with_places(
                        &ctx,
                        out(&counter::tills_for(ctx.handle(), ask.page, ask.purpose).await?)?,
                    )
                    .await
                })
            },
        },
        ActionDef {
            name: "pos.add_till",
            permission: "pos.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A till over one of stock's shelves",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let till: NewTill = read(input)?;
                    out(&counter::add_till(ctx.handle(), till).await?)
                })
            },
        },
        ActionDef {
            name: "pos.update_till",
            permission: "pos.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Rename a till, or close and open it, at the version read",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: TillChange = read(input)?;
                    ctx.remember(&counter::till(ctx.handle(), &change.id).await?);
                    out(&counter::change_till(ctx.handle(), change).await?)
                })
            },
        },
        ActionDef {
            name: "pos.sales",
            permission: "pos.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A day's counter sales, at one till or all, newest first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    let filter: SaleFilter = read(input)?;
                    out(&counter::sales(&ctx, page, filter).await?)
                })
            },
        },
        ActionDef {
            name: "pos.sale",
            permission: "pos.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One counter sale, its lines, its totals and its payments",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    let sale = counter::sale(&ctx, &at.id).await?;
                    let linked = crate::pay::payable(&ctx).is_ok();
                    let mut value = out(&sale)?;
                    let available = crate::pay::available(&ctx, &sale).await?;
                    value["canOpenLink"] = available.into();
                    value["noPayment"] =
                        (sale.draft && !sale.row.lines.is_empty() && !sale.pay_open && !available)
                            .into();
                    value["canSettle"] = (linked && sale.can_settle).into();
                    value["editable"] = sale.editable.into();
                    value["canSms"] =
                        (sale.reversible && counter::communication(&ctx).is_ok()).into();
                    value["invoiceable"] = (sale.invoiceable
                        && xlarge_module_invoice::published::can_invoice_sale(
                            &ctx,
                            &sale.row.id,
                            sale.row.partner.as_deref().unwrap_or_default(),
                        )
                        .await?)
                        .into();
                    value["canReverse"] = counter::can_reverse(ctx.handle(), &sale).await?.into();
                    value["reversalUnfinished"] =
                        counter::reversal_unfinished(&ctx, &sale).await?.into();
                    Ok(value)
                })
            },
        },
        ActionDef {
            name: "pos.receipt",
            permission: "pos.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "A counter sale's receipt, as a printed page",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    counter::receipt(&ctx, &at.id).await
                })
            },
        },
        ActionDef {
            name: "pos.sms_receipt",
            permission: "pos.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Send a completed sale's receipt to a phone by SMS",
            personal: &["phone"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: SmsReceipt = read(input)?;
                    counter::sms_receipt(&ctx, &asked).await
                })
            },
        },
        ActionDef {
            name: "pos.day",
            permission: "pos.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A till's day: how many sales, what they came to, cash and card",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let filter: SaleFilter = read(input)?;
                    out(&counter::day(&ctx, filter).await?)
                })
            },
        },
        ActionDef {
            name: "pos.session",
            permission: "pos.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One till session, its money so far and its Z report once closed",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&counter::session(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "pos.current_session",
            permission: "pos.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The open session of a till, where one is open",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&counter::current_session(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "pos.open_session",
            permission: "pos.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Open a till's session with the cash counted into its drawer",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let opening: NewSession = read(input)?;
                    let opened = counter::open_session(&ctx, opening).await?;
                    let mut answer = out(&opened)?;
                    answer["next"] = serde_json::json!({
                        "screen": "screen:pos.session",
                        "about": { "id": opened.row.id },
                    });
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "pos.close_session",
            permission: "pos.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Close a till's session with the cash counted, and keep its Z report",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let closing: Closing = read(input)?;
                    out(&counter::close_session(&ctx, closing).await?)
                })
            },
        },
        ActionDef {
            name: "pos.z",
            permission: "pos.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A closed session's Z report: totals by method and VAT rate, receipts",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&counter::z_report(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "pos.open_sale",
            permission: "pos.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Start a sale at a till",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let sale: NewSale = read(input)?;
                    let opened = counter::open(&ctx, sale).await?;
                    let mut answer = out(&opened)?;
                    // The sale's own screen opens next, where its lines go.
                    answer["next"] = serde_json::json!({
                        "screen": "screen:pos.sale",
                        "about": { "id": opened.row.id },
                    });
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "pos.add_line",
            permission: "pos.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a product to a sale by its code, at its list price",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let line: NewLine = read(input)?;
                    out(&counter::add_line(&ctx, line).await?)
                })
            },
        },
        ActionDef {
            name: "pos.variant_choices",
            permission: "pos.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The variants a code offers at the till, or that the code is already one",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: VariantAsk = read(input)?;
                    out(&counter::variant_choices(ctx.handle(), &asked.code).await?)
                })
            },
        },
        ActionDef {
            name: "pos.remove_line",
            permission: "pos.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Take a line off a sale not yet completed",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let gone: LineGone = read(input)?;
                    out(&counter::remove_line(&ctx, gone).await?)
                })
            },
        },
        ActionDef {
            name: "pos.complete",
            permission: "pos.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Complete a sale: paid in cash, by card or both, numbered, off the shelf",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let paying: Paying = read(input)?;
                    out(&counter::complete(&ctx, paying).await?)
                })
            },
        },
        ActionDef {
            name: "pos.invoice",
            permission: "pos.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "An e-Archive draft for a completed sale's customer, paid by the sale, once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    let made = counter::invoice(&ctx, &at.id).await?;
                    let mut answer = out(&made)?;
                    answer["next"] = serde_json::json!({
                        "screen": "screen:invoice.invoice",
                        "about": { "id": made.invoice },
                    });
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "pos.reverse",
            permission: "pos.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Undo a completed sale, with a reason: its goods back, its money out of the books",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    #[derive(serde::Deserialize)]
                    #[serde(rename_all = "camelCase")]
                    struct Choice {
                        #[serde(default)]
                        goods_already_back: bool,
                    }
                    let reversing: Reversing = read(input.clone())?;
                    let choice: Choice = read(input)?;
                    out(&counter::reverse_with_stock_choice(
                        &ctx,
                        reversing,
                        choice.goods_already_back,
                    )
                    .await?)
                })
            },
        },
        ActionDef {
            name: "pos.discount",
            permission: "pos.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Give a line or the receipt a discount, at once within the till's limit",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let changing: Discounting = read(input)?;
                    counter::discount(&ctx, changing).await
                })
            },
        },
        ActionDef {
            name: "pos.discount_approved",
            permission: "pos.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Give the discount this approval asked for — only as its effect",
            personal: &[],
            handler: |_ctx, _input| {
                Box::pin(
                    async move { Err(AppError::forbidden("pos.discounted_only_by_its_approval")) },
                )
            },
        },
        ActionDef {
            name: "pos.enroll_cashier",
            permission: "pos.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Set or replace a cashier's four-to-six-digit PIN, kept as an argon2 hash",
            personal: &["pin"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let pin: PinSet = read(input)?;
                    out(&counter::enroll_cashier(&ctx, pin).await?)
                })
            },
        },
        ActionDef {
            name: "pos.cashiers",
            permission: "pos.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The cashiers with a PIN on file, never the hash",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&counter::cashiers(&ctx).await?) }),
        },
        ActionDef {
            name: "pos.sign_in",
            permission: "pos.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Sign in to a till with a four-to-six-digit PIN, locked after five wrong tries",
            personal: &["pin"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let signing: Signing = read(input)?;
                    counter::sign_in(&ctx, signing).await
                })
            },
        },
        ActionDef {
            name: "pos.quick_keys",
            permission: "pos.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A till's favourite products, as quick keys",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let filter: QuickKeyFilter = read(input)?;
                    out(&counter::quick_keys(ctx.handle(), filter).await?)
                })
            },
        },
        ActionDef {
            name: "pos.add_quick_key",
            permission: "pos.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Put a product on a till's quick keys",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let key: NewQuickKey = read(input)?;
                    out(&counter::add_quick_key(ctx.handle(), key).await?)
                })
            },
        },
        ActionDef {
            name: "pos.remove_quick_key",
            permission: "pos.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Take a product off a till's quick keys",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let gone: QuickKeyGone = read(input)?;
                    counter::remove_quick_key(ctx.handle(), gone).await?;
                    Ok(serde_json::json!({ "removed": true }))
                })
            },
        },
        ActionDef {
            name: "pos.floors",
            permission: "pos.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The restaurant's floors",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    out(&restaurant::floors(ctx.handle(), page).await?)
                })
            },
        },
        ActionDef {
            name: "pos.add_floor",
            permission: "pos.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a floor to the plan",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let new: NewFloor = read(input)?;
                    out(&restaurant::add_floor(ctx.handle(), new).await?)
                })
            },
        },
        ActionDef {
            name: "pos.tables",
            permission: "pos.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The tables on the floors, with the QR token of each",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    let filter: TableFilter = read(input)?;
                    out(&restaurant::tables(ctx.handle(), page, filter).await?)
                })
            },
        },
        ActionDef {
            name: "pos.add_table",
            permission: "pos.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Put a table on a floor, served by a till",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let new: NewTable = read(input)?;
                    out(&restaurant::add_table(ctx.handle(), new).await?)
                })
            },
        },
        ActionDef {
            name: "pos.table",
            permission: "pos.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One table and its QR token",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&restaurant::table(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "pos.open_table",
            permission: "pos.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Open the table's order, or read the one already open",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    let opened = restaurant::open_table(&ctx, &at.id).await?;
                    let mut answer = out(&opened)?;
                    answer["next"] = serde_json::json!({
                        "screen": "screen:pos.sale",
                        "about": { "id": opened.row.id },
                    });
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "pos.set_course",
            permission: "pos.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Put a line on a course for the kitchen",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: SettingCourse = read(input)?;
                    out(&restaurant::set_course(&ctx, change).await?)
                })
            },
        },
        ActionDef {
            name: "pos.tip",
            permission: "pos.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            // turkish-on-purpose: the official currency subdivision in the published API summary.
            summary: "Set the tip line in whole kuruş",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let tip: Tipping = read(input)?;
                    out(&restaurant::tip(&ctx, tip).await?)
                })
            },
        },
        ActionDef {
            name: "pos.send_to_kitchen",
            permission: "pos.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Send one course, or every course not yet sent, to the kitchen",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let sending: Sending = read(input)?;
                    out(&restaurant::send_to_kitchen(&ctx, sending).await?)
                })
            },
        },
        ActionDef {
            name: "pos.kitchen_tickets",
            permission: "pos.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The kitchen's tickets, by state or table",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    let filter: TicketFilter = read(input)?;
                    out(&restaurant::tickets(ctx.handle(), page, filter).await?)
                })
            },
        },
        ActionDef {
            name: "pos.advance_ticket",
            permission: "pos.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Move a kitchen ticket on: preparing, ready, served or cancelled",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let advancing: Advancing = read(input)?;
                    out(&restaurant::advance(&ctx, advancing).await?)
                })
            },
        },
        ActionDef {
            name: "pos.split_bill",
            permission: "pos.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Move some lines of a draft onto a second bill",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let split: Splitting = read(input)?;
                    out(&restaurant::split(&ctx, split).await?)
                })
            },
        },
        ActionDef {
            name: "pos.open_kiosk",
            permission: "pos.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Open the counter kiosk for a till, or read the code it already has",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&restaurant::open_kiosk(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "pos.guest_order",
            permission: "pos.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One order a guest sent, waiting for staff or already decided",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&crate::published::guest_order_row(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "pos.guest_orders",
            permission: "pos.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The orders guests sent from the QR menu",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    let filter: crate::model::GuestOrderFilter = read(input)?;
                    out(&restaurant::guest_orders(ctx.handle(), page, filter.state).await?)
                })
            },
        },
        ActionDef {
            name: "pos.accept_guest_order",
            permission: "pos.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Accept a guest's order onto its table's open order",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let decide: GuestDecide = read(input)?;
                    let sale = restaurant::accept_guest_order(&ctx, decide).await?;
                    let mut answer = out(&sale)?;
                    answer["next"] = serde_json::json!({
                        "screen": "screen:pos.sale",
                        "about": { "id": sale.row.id },
                    });
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "pos.refuse_guest_order",
            permission: "pos.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Refuse a guest's order",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let decide: GuestDecide = read(input)?;
                    out(&restaurant::refuse_guest_order(&ctx, decide).await?)
                })
            },
        },
        ActionDef {
            name: "pos.flush_offline",
            permission: "pos.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Send the till's queued sales; each key writes the sale once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let queue: OfflineQueue = read(input)?;
                    out(&offline::flush(&ctx, queue).await?)
                })
            },
        },
        ActionDef {
            name: "pos.offline_receipt",
            permission: "pos.write",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Print a receipt from a queued sale, with no write",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let sale: QueuedSale = read(input)?;
                    let currency = xlarge_platform::tenant::get_by_handle(&ctx)
                        .await?
                        .base_currency;
                    Ok(offline::queued_receipt(&sale, &currency))
                })
            },
        },
        ActionDef {
            name: "pos.customer_display",
            permission: "pos.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The customer display: this till's current sale, lines and total",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&display::customer_display(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "pos.open_pay_link",
            permission: "pos.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Show a pay link for the order total",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    out(&crate::pay::open(&ctx, &asked.id).await?)
                })
            },
        },
        // A scale at the till through the local device bridge (spec 192, H).
        ActionDef {
            name: "pos.scale",
            permission: "pos.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Read the till's scale through the local device bridge",
            personal: &[],
            handler: |_ctx, input| {
                Box::pin(async move {
                    #[derive(Default, serde::Deserialize)]
                    struct Ask {
                        #[serde(default)]
                        device: Option<String>,
                    }
                    let ask: Ask = read(input)?;
                    let device = ask.device.unwrap_or_else(|| "scale".into());
                    let grams = crate::read_scale(&device).await?;
                    out(&serde_json::json!({ "device": device, "grams": grams }))
                })
            },
        },
        ActionDef {
            name: "pos.settle_pay",
            permission: "pos.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Close the sale when the pay link is paid",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: PayAsk = read(input)?;
                    out(&crate::pay::settle(&ctx, asked).await?)
                })
            },
        },
    ]
}

pub const WRITE_COMPANIES: &[WriteCompany] = &[
    at_till("pos.open_session"),
    at_till("pos.open_sale"),
    at_till("pos.add_table"),
];

const fn at_till(action: &'static str) -> WriteCompany {
    WriteCompany {
        action,
        fields: &["till"],
        resolve: |ctx, input| {
            Box::pin(async move {
                let handle = ctx.handle();
                let till: String = read(input["till"].clone())?;
                counter::till_company(handle, &till).await.map(Some)
            })
        },
    }
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: WRITE_COMPANIES,
        records: &[
            ("pos.add_quick_key", "till", "pos_till"),
            ("pos.discount", "id", "pos_sale"),
            ("pos.flush_offline", "till", "pos_till"),
            ("pos.remove_quick_key", "id", "pos_quick_key"),
            ("pos.sign_in", "till", "pos_till"),
            ("pos.sms_receipt", "id", "pos_sale"),
        ],
        current: &[
            "pos.add_floor",
            "pos.add_till",
            "pos.discount_approved",
            "pos.enroll_cashier",
        ],
    };

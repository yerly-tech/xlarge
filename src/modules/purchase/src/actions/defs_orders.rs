use super::*;

pub(super) fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "purchase.orders",
            permission: "purchase.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of purchase orders, newest first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let filter: OrderFilter = read(input.clone())?;
                    let page: Page = read(input)?;
                    out(&orders::list(ctx.handle(), page, filter).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.late",
            permission: "purchase.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Purchase lines still open past the day they were expected",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    out(&orders::late(ctx.handle(), &ctx.today().to_string()).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.order",
            permission: "purchase.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One purchase order, its lines and what arrived for them",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    let order = orders::get(ctx.handle(), &at.id).await?;
                    let mut value = out(&order)?;
                    value["canMail"] = (order.sendable
                        && crate::mailing::supplier_address(ctx.handle(), &order.row.partner)
                            .await
                            .is_ok())
                    .into();
                    value["canHold"] = (order.billable
                        && xlarge_module_partners::published::auto_post(
                            ctx.handle(),
                            &order.row.partner,
                        )
                        .await?)
                        .into();
                    Ok(value)
                })
            },
        },
        ActionDef {
            name: "purchase.order_line",
            permission: "purchase.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One line of a purchase order and what arrived for it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&orders::line(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.create_order",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A new draft purchase order with a supplier",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewOrder = read(input)?;
                    let made = orders::create(&ctx, input).await?;
                    leading_to(&made, "screen:purchase.order", &made.row.id.clone())
                })
            },
        },
        ActionDef {
            name: "purchase.update_order",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a purchase order's supplier, currency or note",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: OrderChange = read(input)?;
                    out(&orders::update(&ctx, change).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.note_waybill",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Store the supplier's despatch number on a dropship order",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let note: DespatchNote = read(input)?;
                    out(&orders::note_despatch(&ctx, &note.id, &note.number).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.set_billing",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Choose whether a purchase order is billed by what was ordered or by what arrived",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewBilling = read(input)?;
                    out(&orders::set_billing(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.lock_order",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Lock a purchase order so its terms and lines stay as they are",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&orders::lock(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.unlock_order",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Unlock a purchase order so it can be changed again",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&orders::unlock(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.send_order",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "E-mail an approved purchase order to its supplier, as a PDF",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&mailing::send_order(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.add_line",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a line to a purchase order",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewLine = read(input)?;
                    out(&orders::add_line(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.update_line",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a purchase order line's quantity or price",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: LineChange = read(input)?;
                    out(&orders::update_line(&ctx, change).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.remove_line",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take a line off a purchase order",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&orders::remove_line(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.submit",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Send a purchase order for approval, or approve it at once below every tier",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&orders::submit(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.withdraw",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Take a purchase order waiting for approval back to draft",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&orders::withdraw(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.cancel",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Cancel a purchase order before anything arrived for it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&orders::cancel(&ctx, at).await?)
                })
            },
        },
        // Run by the approval engine's effect only: nobody calls it directly.
        ActionDef {
            name: "purchase.approve",
            permission: "purchase.approve",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Approve a purchase order — only as the effect of its approval",
            personal: &[],
            handler: |_ctx, _input| {
                Box::pin(async move {
                    Err(AppError::forbidden(
                        "purchase.approved_only_by_its_approval",
                    ))
                })
            },
        },
        ActionDef {
            name: "purchase.receive",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Receive goods for a purchase order line onto a shelf",
            personal: &[],
            handler: |ctx, mut input| {
                Box::pin(async move {
                    let (day, check_count) =
                        xlarge_module_stock::published::movement_day(&ctx, &mut input).await?;
                    let input: Receiving = read(input)?;
                    out(&orders::receive_on(&ctx, input, day, check_count).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.enter_invoice",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Enter the supplier's invoice for what arrived on an order and was not billed yet",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewSupplierInvoice = read(input)?;
                    out(&supplier_invoices::enter(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.debit_note",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A debit note on a supplier's invoice, dated by the person and numbered on its own series",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: debit::NewDebit = read(input)?;
                    out(&debit::issue(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.hold_bill",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Hold a supplier's invoice until a future day; the daily job enters it then",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewSupplierInvoice = read(input)?;
                    out(&bill_hold::hold(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.apply_payment_term",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Copy a payment term onto a supplier's invoice and work out the due days",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ApplyBillTerm = read(input)?;
                    let id = input.id.clone();
                    terms::apply(&ctx, input).await?;
                    leading_to(
                        &payments::shown(ctx.handle(), &id).await?,
                        "screen:purchase.supplier_invoice",
                        &id,
                    )
                })
            },
        },
    ]
}

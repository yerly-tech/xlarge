use super::*;

pub(super) fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "website.wishes",
            permission: "website.portal",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "A portal customer's own wishlist",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let subject = wish::portal_customer(ctx.principal())?;
                    out(wish::list(ctx.handle(), &subject).await?)
                })
            },
        },
        ActionDef {
            name: "website.add_wish",
            permission: "website.portal",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A portal customer keeps a published listing",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let subject = wish::portal_customer(ctx.principal())?;
                    let target: WishTarget =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    out(wish::add(ctx.handle(), &subject, &target.listing).await?)
                })
            },
        },
        ActionDef {
            name: "website.drop_wish",
            permission: "website.portal",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A portal customer leaves a listing",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let subject = wish::portal_customer(ctx.principal())?;
                    let target: WishTarget =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    if let Ok(Some(found)) = wish::list(ctx.handle(), &subject)
                        .await
                        .map(|rows| rows.into_iter().find(|row| row.listing == target.listing))
                    {
                        ctx.remember(&found);
                    }
                    out(wish::drop_one(ctx.handle(), &subject, &target.listing).await?)
                })
            },
        },
        ActionDef {
            name: "website.tell_when_in_stock",
            permission: "website.portal",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A portal customer asks to be told when a kept listing is back",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let subject = wish::portal_customer(ctx.principal())?;
                    let target: WishTarget =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    out(wish::ask_to_be_told(ctx.handle(), &subject, &target.listing).await?)
                })
            },
        },
        ActionDef {
            name: "website.tell_waiting",
            permission: "website.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Send the back-in-stock mails that are due",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let sent = stock_notice::tell_waiting(&ctx).await?;
                    let answer = serde_json::json!({ "sent": sent });
                    if sent == 0 {
                        Ok(xlarge_platform::registry::unchanged(answer))
                    } else {
                        Ok(answer)
                    }
                })
            },
        },
        ActionDef {
            name: "website.remind_carts",
            permission: "website.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Send the abandoned-cart reminders that are due",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let sent = cart::remind(&ctx).await?;
                    let answer = serde_json::json!({ "sent": sent });
                    if sent == 0 {
                        Ok(xlarge_platform::registry::unchanged(answer))
                    } else {
                        Ok(answer)
                    }
                })
            },
        },
        ActionDef {
            name: "website.release_event_seats",
            permission: "website.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Finish what was paid on the site, and free event seats whose payment was not finished in time",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    // Run both before reporting the first refusal to the job.
                    let freed = crate::tickets::release_seats(&ctx).await;
                    let ordered = cart::finish_paid(&ctx).await;
                    let (freed, ordered) = (freed?, ordered?);
                    let answer = serde_json::json!({ "freed": freed, "ordered": ordered });
                    if freed == 0 && ordered == 0 {
                        Ok(xlarge_platform::registry::unchanged(answer))
                    } else {
                        Ok(answer)
                    }
                })
            },
        },
    ]
}

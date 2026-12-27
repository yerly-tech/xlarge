use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind};

use crate::model::{
    At, ById, FiguresOf, Filter, LineChange, NewLine, NewQuote, PriceOf, QuoteChange, SettingPrice,
};

use super::{
    QUOTE_TAKES, accept, add_line, create, figures, get, include_line, line, line_price, line_row,
    lines::leading_to, list, out, price::read_price, price_of, reject, remove_line, revise, row,
    send, set_price, sheet, shown, shown_line, update, update_line,
};

pub(super) fn quotes() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "sales.quotes",
            permission: "sales.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of quotes, newest first, each with what it comes to",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input.clone())?;
                    let filter: Filter = xlarge_platform::wire::read(input)?;
                    out(list(ctx.handle(), page, filter).await?)
                })
            },
        },
        ActionDef {
            name: "sales.quote",
            permission: "sales.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One quote, its lines and its totals",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    out(shown(&ctx, get(ctx.handle(), &at.id).await?).await?)
                })
            },
        },
        ActionDef {
            name: "sales.line",
            permission: "sales.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One line of a quote, what it comes to, and its quote",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    out(shown_line(&ctx, line(ctx.handle(), &at.id).await?).await?)
                })
            },
        },
        ActionDef {
            name: "sales.quote_sheet",
            permission: "sales.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "A quote as a printed document: its lines, heading and totals",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input.clone())?;
                    let language = input.get("language").and_then(|language| language.as_str());
                    sheet(&ctx, &at.id, language).await
                })
            },
        },
        ActionDef {
            name: "sales.figures",
            permission: "sales.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A year's quotes in figures: written, sent, won, lost, and what was won",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let of: FiguresOf = xlarge_platform::wire::read(input)?;
                    let year = of.year.unwrap_or_else(|| ctx.today().year());
                    out(figures(ctx.handle(), year, ctx.timezone()).await?)
                })
            },
        },
        ActionDef {
            name: "sales.create_quote",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Start a quote for a customer (partner: a reference such as @n1, never a name or value; optional currency, validUntil and note), numbered from the workspace's series",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewQuote = xlarge_platform::wire::read(input)
                        .map_err(|err| err.with("valid", QUOTE_TAKES))?;
                    // The new quote's own screen next, where its lines go.
                    leading_to(&shown(&ctx, create(&ctx, input).await?).await?)
                })
            },
        },
        ActionDef {
            name: "sales.update_quote",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a draft quote's customer, currency, validity or note",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: QuoteChange = xlarge_platform::wire::read(input)?;
                    ctx.remember(&row(ctx.handle(), &change.id).await?);
                    out(shown(&ctx, update(&ctx, change).await?).await?)
                })
            },
        },
        ActionDef {
            name: "sales.line_price",
            permission: "sales.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "What a line would be priced at on a draft quote, before it is added",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewLine = xlarge_platform::wire::read(input)?;
                    out(line_price(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "sales.add_line",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a line to a draft quote: a test panel, a product or words",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewLine = xlarge_platform::wire::read(input)?;
                    out(shown_line(&ctx, add_line(&ctx, input).await?).await?)
                })
            },
        },
        ActionDef {
            name: "sales.update_line",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a line of a draft quote",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: LineChange = xlarge_platform::wire::read(input)?;
                    ctx.remember(&line_row(ctx.handle(), &change.id).await?);
                    out(shown(&ctx, update_line(ctx.handle(), change).await?).await?)
                })
            },
        },
        ActionDef {
            name: "sales.include_line",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Add an optional line to the quote's total. The priced line stays as it is",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = xlarge_platform::wire::read(input)?;
                    ctx.remember(&line_row(ctx.handle(), &at.id).await?);
                    out(include_line(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "sales.remove_line",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take a line off a draft quote",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    ctx.remember(&line_row(ctx.handle(), &at.id).await?);
                    // Back to the quote the line was on.
                    leading_to(&shown(&ctx, remove_line(ctx.handle(), &at.id).await?).await?)
                })
            },
        },
        ActionDef {
            name: "sales.send",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Send a draft quote to its customer; its lines are then as sent",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = xlarge_platform::wire::read(input)?;
                    out(shown(&ctx, send(&ctx, at).await?).await?)
                })
            },
        },
        ActionDef {
            name: "sales.accept",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Record the customer's yes to a sent quote; the laboratory opens its request",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = xlarge_platform::wire::read(input)?;
                    out(shown(&ctx, accept(&ctx, at).await?).await?)
                })
            },
        },
        ActionDef {
            name: "sales.reject",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Record the customer's no to a sent quote",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = xlarge_platform::wire::read(input)?;
                    out(shown(&ctx, reject(&ctx, at).await?).await?)
                })
            },
        },
        ActionDef {
            name: "sales.revise",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Start the next revision of a sent or rejected quote, as a draft",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = xlarge_platform::wire::read(input)?;
                    // The new revision's own screen next.
                    leading_to(&shown(&ctx, revise(&ctx, at).await?).await?)
                })
            },
        },
        ActionDef {
            name: "sales.price_of",
            permission: "sales.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "What a product or a test panel sells for",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let of: PriceOf = xlarge_platform::wire::read(input)?;
                    out(price_of(&ctx, of).await?)
                })
            },
        },
        ActionDef {
            name: "sales.set_price",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Set a product's or a test panel's list price and default VAT rate",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: SettingPrice = xlarge_platform::wire::read(input)?;
                    ctx.remember(&read_price(&ctx, &input.id).await?);
                    out(set_price(&ctx, input).await?)
                })
            },
        },
    ]
}

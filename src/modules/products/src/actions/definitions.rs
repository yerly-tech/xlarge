use xlarge_platform::error::AppError;
use xlarge_platform::page::{Listing, Page};
use xlarge_platform::registry::{ActionDef, ActionKind};

use crate::categories;
use crate::model::{
    At, ById, CategoryChange, Change, Converting, Filter, NewAttribute, NewAttributeValue,
    NewCategory, NewRecord, NewTag, NewVariant, ProductAttributes, ProductTags, Scanned, TagChange,
    VariantFilter, VariantPick,
};
use crate::tags;
use crate::variants;

use super::records::{archive, convert, create, get, list, restore, scan, update};

pub fn definitions() -> Vec<ActionDef> {
    let mut actions = vec![
        ActionDef {
            name: "products.create",
            permission: "products.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Add a product",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewRecord =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    let record = create(ctx.handle(), input).await?;
                    serde_json::to_value(record)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "products.get",
            permission: "products.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One product by id",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    let record = get(ctx.handle(), &at.id).await?;
                    serde_json::to_value(record)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "products.scan",
            permission: "products.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The product a scanned code names, by barcode or by SKU",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let scanned: Scanned =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    let record = scan(ctx.handle(), &scanned.code).await?;
                    serde_json::to_value(record)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "products.list",
            permission: "products.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of products",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input.clone())?;
                    let filter: Filter = xlarge_platform::wire::read(input)?;
                    let listing = list(ctx.handle(), page, filter.include_archived).await?;
                    xlarge_platform::page::answer(listing).await
                })
            },
        },
        ActionDef {
            name: "products.convert",
            permission: "products.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A quantity counted in some unit, in the product's own",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Converting =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    let answer = convert(ctx.handle(), asked).await?;
                    serde_json::to_value(answer)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "products.update",
            permission: "products.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a product, at the version you read",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = serde_json::from_value(input.clone())
                        .map_err(|err| AppError::bad_input(&err))?;
                    let change: Change =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    ctx.remember(&get(ctx.handle(), &at.id).await?);
                    let record = update(ctx.handle(), &at.id, change).await?;
                    serde_json::to_value(record)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "products.archive",
            permission: "products.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Put a product away without deleting it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    ctx.remember(&get(ctx.handle(), &at.id).await?);
                    let record = archive(ctx.handle(), &at.id, at.version).await?;
                    serde_json::to_value(record)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "products.restore",
            permission: "products.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Bring a product back from the archive",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    ctx.remember(&get(ctx.handle(), &at.id).await?);
                    let record = restore(ctx.handle(), &at.id, at.version).await?;
                    serde_json::to_value(record)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "products.categories",
            permission: "products.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The product categories and the accounts and tax a product takes from one",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let rows = categories::all(ctx.handle()).await?;
                    xlarge_platform::page::answer(Listing {
                        rows,
                        next_cursor: None,
                    })
                    .await
                })
            },
        },
        ActionDef {
            name: "products.add_category",
            permission: "products.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Add a product category, with its default accounts and tax",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewCategory =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    let row = categories::add(ctx.handle(), input).await?;
                    serde_json::to_value(row).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "products.update_category",
            permission: "products.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a product category, at the version you read",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: CategoryChange =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    ctx.remember(&categories::get(ctx.handle(), &change.id).await?);
                    let row = categories::update(ctx.handle(), change).await?;
                    serde_json::to_value(row).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "products.tags",
            permission: "products.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The tags a product can carry",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let rows = tags::all(ctx.handle()).await?;
                    xlarge_platform::page::answer(Listing {
                        rows,
                        next_cursor: None,
                    })
                    .await
                })
            },
        },
        ActionDef {
            name: "products.add_tag",
            permission: "products.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Add a tag a product can carry",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewTag =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    let row = tags::add(ctx.handle(), input).await?;
                    serde_json::to_value(row).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "products.update_tag",
            permission: "products.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Rename a tag, or archive it, at the version you read",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: TagChange =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    ctx.remember(&tags::get(ctx.handle(), &change.id).await?);
                    let row = tags::update(ctx.handle(), change).await?;
                    serde_json::to_value(row).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "products.set_tags",
            permission: "products.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Set the tags a product carries, replacing the ones it had",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ProductTags =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    ctx.remember(&get(ctx.handle(), &input.id).await?);
                    let tags = tags::live(ctx.handle(), &input.tags).await?;
                    tags::set(ctx.handle(), &input.id, input.version, tags).await?;
                    let row = get(ctx.handle(), &input.id).await?;
                    serde_json::to_value(row).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
    ];
    actions.extend([
        ActionDef {
            name: "products.attributes",
            permission: "products.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The attributes a product can vary by, and their values",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let rows = variants::all(ctx.handle()).await?;
                    xlarge_platform::page::answer(Listing {
                        rows,
                        next_cursor: None,
                    })
                    .await
                })
            },
        },
        ActionDef {
            name: "products.add_attribute",
            permission: "products.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Add an attribute a product can vary by, with its values",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewAttribute =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    let row = variants::add_attribute(ctx.handle(), input).await?;
                    serde_json::to_value(row).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "products.archive_attribute",
            permission: "products.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Put an attribute away without deleting it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    ctx.remember(&variants::get_attribute(ctx.handle(), &at.id).await?);
                    let row = variants::archive_attribute(ctx.handle(), &at.id, at.version).await?;
                    serde_json::to_value(row).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "products.restore_attribute",
            permission: "products.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Bring an attribute back from the archive",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    ctx.remember(&variants::get_attribute(ctx.handle(), &at.id).await?);
                    let row = variants::restore_attribute(ctx.handle(), &at.id, at.version).await?;
                    serde_json::to_value(row).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "products.add_attribute_value",
            permission: "products.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Add one value to an attribute",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewAttributeValue =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    let row = variants::add_attribute_value(ctx.handle(), input).await?;
                    serde_json::to_value(row).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "products.set_attributes",
            permission: "products.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Set the attributes a product varies by, replacing the ones it had",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ProductAttributes =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    ctx.remember(&get(ctx.handle(), &input.id).await?);
                    let row = variants::set_on_product(ctx.handle(), input).await?;
                    serde_json::to_value(row).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "products.variants",
            permission: "products.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of variants, for one product or all of them",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input.clone())?;
                    let filter: VariantFilter = xlarge_platform::wire::read(input)?;
                    let listing = variants::list(ctx.handle(), page, filter).await?;
                    xlarge_platform::page::answer(listing).await
                })
            },
        },
        ActionDef {
            name: "products.add_variant",
            permission: "products.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Write a variant: one combination of a product's values",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewVariant =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    ctx.remember(&get(ctx.handle(), &input.product).await?);
                    let row = variants::add_variant(ctx.handle(), input).await?;
                    serde_json::to_value(row).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "products.variant",
            permission: "products.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "The variant of a combination, written the first time it is used",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: VariantPick =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    ctx.remember(&get(ctx.handle(), &input.product).await?);
                    let row = variants::first_use(ctx.handle(), input).await?;
                    serde_json::to_value(row).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "products.archive_variant",
            permission: "products.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Put a variant away without deleting it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    ctx.remember(&variants::get_variant(ctx.handle(), &at.id).await?);
                    let row = variants::archive_variant(ctx.handle(), &at.id, at.version).await?;
                    serde_json::to_value(row).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "products.restore_variant",
            permission: "products.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Bring a variant back from the archive",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At =
                        serde_json::from_value(input).map_err(|err| AppError::bad_input(&err))?;
                    ctx.remember(&variants::get_variant(ctx.handle(), &at.id).await?);
                    let row = variants::restore_variant(ctx.handle(), &at.id, at.version).await?;
                    serde_json::to_value(row).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
    ]);
    actions.extend(crate::combos::definitions());
    actions.push(
        xlarge_platform::similar::definition("products")
            .expect("products declares a similar source"),
    );
    actions
}

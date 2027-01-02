//! The pick list, and what stock says about one order.

use super::*;

/// The batches on one company's shelves for one product, the soonest to expire
/// first. A pick list supplies `today` to exclude expired and removed batches.
/// A manual shipment looks up the named batch first and checks it separately.
///
/// `company` is the sales order's. A restricted person working in another
/// company is offered nothing: shipping refuses that shelf the way a move
/// does (spec 189). `variant` none is the product's default.
pub(super) async fn on_shelves(
    handle: &Handle,
    product: &str,
    today: Option<&str>,
    variant: Option<&str>,
    company: &str,
    withheld: &mut Option<AppError>,
) -> Result<Vec<Pick>> {
    let scope = handle.company_scope();
    if scope.restricted && scope.current.as_deref() != Some(company) {
        return Ok(Vec::new());
    }
    #[derive(Deserialize, SurrealValue)]
    struct Row {
        lot_id: Option<String>,
        lot: Option<String>,
        location: String,
        place: String,
        expires_on: Option<String>,
        qty: Decimal,
        arrived: Option<String>,
        path: String,
        removal: Option<String>,
        removal_days: Option<i64>,
    }
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(
            "SELECT IF lot = NONE THEN NONE ELSE record::id(lot) END AS lot_id,
                    IF lot = NONE THEN NONE ELSE lot.code END AS lot,
                    record::id(location) AS location, location.code AS place,
                    IF lot = NONE THEN NONE ELSE lot.expires_on END AS expires_on, qty,
                    IF lot = NONE THEN NONE ELSE <string>lot.created_at END AS arrived,
                    array::join(array::filter([
                        location.parent.parent.parent.parent.code,
                        location.parent.parent.parent.code,
                        location.parent.parent.code, location.parent.code, location.code
                    ], |$v| $v != NONE), ' / ') AS path,
                    type::record('stock_item', record::id(product)).removal_days AS removal_days,
                    IF product.category = NONE THEN location.removal
                    ELSE IF product.category.stock_removal = NONE THEN location.removal
                    ELSE product.category.stock_removal END AS removal
             FROM stock_on_hand
             -- Consignment is on the shelf and is not ours to promise (spec 178).
             -- The shelf is the order's company (spec 189). None is the default
             -- size; a named size is that variant. The id is a bound value.
             WHERE product = type::record('product', $product)
               AND location.kind = 'internal' AND qty > 0dec
               AND owner = NONE
               AND (location.warehouse.company ?? type::record('company', 'the')) = type::record('company', $shelf_company)
               AND variant = IF ($variant ?? NONE) = NONE THEN NONE
                             ELSE type::record('product_variant', $variant) END
               AND ($xl_open = true OR record::id(location.warehouse.company ?? type::record('company', 'the')) IN $xl_companies)",
        )
        .bind(("product", product.to_string()))
        .bind(("variant", variant.map(str::to_string)))
        .bind(("shelf_company", company.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let mut rows: Vec<Row> = response.take(0).map_err(AppError::from)?;
    if let Some(today) = today {
        rows.retain(|row| {
            if row.expires_on.as_deref().is_some_and(|on| on < today) {
                return false;
            }
            if let Some(lot) = row.lot.as_deref()
                && let Some(day) =
                    crate::removal::past_removal(row.expires_on.as_deref(), row.removal_days, today)
            {
                withheld.get_or_insert_with(|| crate::removal::removed(lot, day));
                return false;
            }
            true
        });
    }
    // A category's strategy is already folded into each line. Where the lines
    // do not agree, the list keeps the order it had: soonest expiry, then shelf.
    let way = crate::removal::agreed(rows.iter().map(|row| row.removal.as_deref()));
    rows.sort_by(|a, b| {
        crate::removal::before(
            way,
            &crate::removal::Key {
                arrived: a.arrived.clone(),
                lot_id: a.lot_id.clone(),
                expires_on: a.expires_on.clone(),
                place: a.place.clone(),
                path: a.path.clone(),
            },
            &crate::removal::Key {
                arrived: b.arrived.clone(),
                lot_id: b.lot_id.clone(),
                expires_on: b.expires_on.clone(),
                place: b.place.clone(),
                path: b.path.clone(),
            },
        )
    });
    Ok(rows
        .into_iter()
        .map(|row| Pick {
            line: String::new(),
            description: String::new(),
            sku: String::new(),
            lot: row.lot,
            place: row.place,
            expires_on: row.expires_on,
            qty: row.qty,
            product: product.to_string(),
            lot_id: row.lot_id,
            location: row.location,
            variant: variant.map(str::to_string),
            counts: None,
            reserve: None,
        })
        .collect())
}

/// One product's goods on one shelf: its size, its batch and the place. Goods
/// without a batch share `None`, so the product has to be part of it.
type Shelf = (String, Option<String>, Option<String>, String);

fn shelf(pick: &Pick) -> Shelf {
    (
        pick.product.clone(),
        pick.variant.clone(),
        pick.lot_id.clone(),
        pick.location.clone(),
    )
}

/// What to take off the shelves for every line still to ship, today.
pub(super) async fn pick_list(
    handle: &Handle,
    order: &OrderToDeliver,
    states: &[LineState],
    today: &str,
    withheld: &mut Option<AppError>,
) -> Result<(Vec<Pick>, bool)> {
    let mut restricted = false;
    let mut picks = Vec::new();
    // What earlier lines of the same product and size already took from a batch.
    let mut taken: BTreeMap<Shelf, Decimal> = BTreeMap::new();
    // Only unreserved units are shared between order lines. A hold is
    // consumed by its own line, even after scrap has reduced the balance.
    let mut used = BTreeMap::<(String, Option<String>), Decimal>::new();
    for state in states.iter().filter(|state| state.to_ship > Decimal::ZERO) {
        let Some(line) = order.lines.iter().find(|line| line.id == state.line) else {
            continue;
        };
        let (Some(product), Some(sku)) = (&line.product, &line.sku) else {
            continue;
        };
        let parts = crate::kits::components(handle, product).await?;
        if !parts.is_empty() {
            let mut possible = state.to_ship;
            let mut physical = state.to_ship;
            for part in &parts {
                let mut free = Decimal::ZERO;
                for found in on_shelves(
                    handle,
                    &part.component,
                    Some(today),
                    None,
                    &order.company,
                    withheld,
                )
                .await?
                {
                    let key = shelf(&found);
                    let left = found.qty - taken.get(&key).copied().unwrap_or_default();
                    if left > Decimal::ZERO {
                        free += left;
                    }
                }
                physical = physical.min(crate::kits::kits_from(free, part.qty));
                let shared =
                    reserving::free_of(handle, &part.component, None, &order.company, today)
                        .await?
                        - used
                            .get(&(part.component.clone(), None))
                            .copied()
                            .unwrap_or_default();
                possible = possible.min(
                    state.reserved + crate::kits::kits_from(shared.max(Decimal::ZERO), part.qty),
                );
            }
            restricted |= possible < physical;
            possible = possible.min(physical);
            if possible > state.reserved {
                for part in &parts {
                    *used.entry((part.component.clone(), None)).or_default() +=
                        (possible - state.reserved) * part.qty;
                }
            }
            if possible <= Decimal::ZERO {
                continue;
            }
            let mut first = true;
            for part in &parts {
                let mut need = possible * part.qty;
                for found in on_shelves(
                    handle,
                    &part.component,
                    Some(today),
                    None,
                    &order.company,
                    withheld,
                )
                .await?
                {
                    if need <= Decimal::ZERO {
                        break;
                    }
                    let key = shelf(&found);
                    let left = found.qty - taken.get(&key).copied().unwrap_or_default();
                    if left <= Decimal::ZERO {
                        continue;
                    }
                    let qty = need.min(left);
                    *taken.entry(key).or_default() += qty;
                    need -= qty;
                    picks.push(Pick {
                        line: line.id.clone(),
                        description: part.name.clone(),
                        sku: part.sku.clone(),
                        qty,
                        counts: Some(if first { possible } else { Decimal::ZERO }),
                        reserve: Some(format!("{}-kit-{}", line.id, part.component)),
                        ..found
                    });
                    first = false;
                }
            }
            continue;
        }
        let shelf_variant =
            crate::actions::receipt_variant(handle, product, line.variant.as_deref()).await?;
        let shared = used
            .entry((product.clone(), shelf_variant.clone()))
            .or_default();
        let free = reserving::free_of(
            handle,
            product,
            shelf_variant.as_deref(),
            &order.company,
            today,
        )
        .await?;
        let limit = state
            .to_ship
            .min(state.reserved + (free - *shared).max(Decimal::ZERO));
        let mut needs = limit;
        let shelves = on_shelves(
            handle,
            product,
            Some(today),
            shelf_variant.as_deref(),
            &order.company,
            withheld,
        )
        .await?;
        let physical: Decimal = shelves
            .iter()
            .map(|p| p.qty - taken.get(&shelf(p)).copied().unwrap_or_default())
            .sum();
        restricted |= limit < state.to_ship.min(physical);
        for found in shelves {
            if needs <= Decimal::ZERO {
                break;
            }
            let key = shelf(&found);
            let left = found.qty - taken.get(&key).copied().unwrap_or_default();
            if left <= Decimal::ZERO {
                continue;
            }
            let qty = needs.min(left);
            *taken.entry(key).or_default() += qty;
            needs -= qty;
            picks.push(Pick {
                line: line.id.clone(),
                description: line.description.clone(),
                sku: sku.clone(),
                qty,
                ..found
            });
        }
        *shared += (limit - needs - state.reserved).max(Decimal::ZERO);
    }
    Ok((picks, restricted))
}

async fn deliveries_of(handle: &Handle, order: &str) -> Result<Vec<DeliveryRef>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, code, shipped_on FROM stock_delivery
             WHERE sales_order = type::record('sales_order', $order) ORDER BY code",
        )
        .bind(("order", order.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// What stock says about one order, on `today`.
pub async fn view(handle: &Handle, id: &str, today: &str) -> Result<OrderDelivery> {
    let order = order_named(handle, id).await?;
    let lines = line_states(handle, &order).await?;
    let confirmed = order.state == "confirmed";
    let (picks, restricted) = if confirmed {
        pick_list(handle, &order, &lines, today, &mut None).await?
    } else {
        (Vec::new(), false)
    };
    Ok(OrderDelivery {
        partly_held: restricted && !picks.is_empty(),
        all_held: restricted && picks.is_empty(),
        reservable: confirmed
            && lines.iter().any(|line| {
                line.kind.as_deref() == Some("stocked") && line.reserved < line.to_ship
            }),
        shippable: confirmed && !picks.is_empty(),
        consignment: confirmed
            && !picks.is_empty()
            && crate::carriers::hired(handle, &order.id).await?.is_some(),
        draft: order.state == "draft",
        placed: order.state != "draft",
        deliveries: deliveries_of(handle, &order.id).await?,
        order: order.id,
        code: order.code,
        state: order.state,
        lines,
        picks,
    })
}

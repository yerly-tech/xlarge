//! Writing a delivery note, reading it back, and the actions that reach them.

use super::*;

/// The series, made the first time a note is written.
async fn the_series(handle: &Handle) -> Result<()> {
    series::ensure(
        handle,
        series::NewSeries {
            key: SERIES.into(),
            prefix: "IRS-".into(),
            padding: 4,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await
    .map(|_| ())
}

fn above_nothing(value: Decimal, field: &'static str) -> Result<Decimal> {
    if value <= Decimal::ZERO {
        return Err(AppError::new("stock.bad_weight").on_field(field));
    }
    Ok(value)
}

fn parcels_of(value: i64) -> Result<i64> {
    if value < 1 {
        return Err(AppError::new("stock.bad_parcels").on_field("parcels"));
    }
    Ok(value)
}

/// Write one delivery note for these picks: the moves from each shelf to the
/// customer, the note's lines, and what was held for them lowered — in one
/// transaction. No line ships more than it still needs. When the order was
/// charged for a carrier, the weight and the parcels are required and the
/// tracking number comes from the domestic client.
async fn ship(
    ctx: &Ctx,
    day: &str,
    check_count: Option<bool>,
    order: &OrderToDeliver,
    picks: Vec<Pick>,
    weight_kg: Option<Decimal>,
    parcels: Option<i64>,
) -> Result<Delivery> {
    let handle = ctx.handle();
    if order.state != "confirmed" {
        return Err(AppError::new("stock.order_not_confirmed").on_field("order"));
    }
    if picks.is_empty() {
        return Err(AppError::new("stock.nothing_to_ship"));
    }
    let states = line_states(handle, order).await?;
    let mut asked: BTreeMap<&str, Decimal> = BTreeMap::new();
    for pick in &picks {
        *asked.entry(pick.line.as_str()).or_default() += pick.counts.unwrap_or(pick.qty);
    }
    // What each line may have shipped in all, once this note is written. The
    // check here is a read; the transaction checks it again against the notes
    // written by then, so a second press at the same moment ships nothing.
    let mut limits = Vec::new();
    for (line, qty) in &asked {
        let state = states
            .iter()
            .find(|state| state.line == *line)
            .ok_or_else(|| AppError::not_found("stock.no_such_order_line").on_field("line"))?;
        if *qty > state.to_ship {
            return Err(AppError::new("stock.ships_more_than_ordered")
                .with("asked", qty.to_string())
                .with("left", state.to_ship.to_string())
                .on_field("qty"));
        }
        limits.push(serde_json::json!({
            "line": line, "asked": qty.to_string(),
            "cap": (state.shipped + state.to_ship).to_string(),
        }));
    }
    // The unit each product is counted in, from products: a move carries it,
    // and its guard refuses one the product is no longer counted in.
    let mut units: BTreeMap<String, String> = BTreeMap::new();
    for pick in &picks {
        if !units.contains_key(&pick.sku) {
            let found = xlarge_module_products::published::by_sku(handle, &pick.sku)
                .await?
                .ok_or_else(|| AppError::not_found("stock.no_such_product").on_field("sku"))?;
            units.insert(pick.sku.clone(), found.unit);
        }
    }
    let picks: Vec<serde_json::Value> = picks
        .iter()
        .enumerate()
        .map(|(at, pick)| {
            serde_json::json!({
                "position": at + 1,
                "unit": units.get(&pick.sku),
                "line": pick.line, "product": pick.product, "lot": pick.lot_id,
                "variant": pick.variant, "location": pick.location, "qty": pick.qty.to_string(),
                "description": pick.description,
                "set_counts": pick.counts.is_some(),
                "counts": pick.counts.map(|qty| qty.to_string()).unwrap_or_default(),
                "reserve": pick.reserve.clone().unwrap_or_else(|| pick.line.clone()),
            })
        })
        .collect();
    the_series(handle).await?;
    let period = series::period_now(handle, SERIES, ctx.timezone()).await?;
    let take = series::taking(SERIES, &period, "code")?;
    let id = ids::new_id();
    let hired = crate::carriers::hired(handle, &order.id).await?;
    let (carrier_id, tracking) = if let Some(carrier) = &hired {
        let weight = weight_kg
            .ok_or_else(|| AppError::new("stock.consignment_needed").on_field("weightKg"))?;
        let parcels =
            parcels.ok_or_else(|| AppError::new("stock.consignment_needed").on_field("parcels"))?;
        above_nothing(weight, "weightKg")?;
        parcels_of(parcels)?;
        let tracking = crate::carriers::book_domestic(&crate::carriers::Consignment {
            reference: &id,
            parcels,
            weight_kg: weight,
        })?;
        (Some(carrier.clone()), Some(tracking))
    } else {
        if let Some(weight) = weight_kg {
            above_nothing(weight, "weightKg")?;
        }
        if let Some(count) = parcels {
            parcels_of(count)?;
        }
        (None, None)
    };
    let weight_bind = weight_kg.map(|qty| qty.to_string());
    // What the note cost leaves the books with it (spec 079): the shelf lines
    // its moves just costed at the average of their moment, in this
    // transaction, so the cost of the sale cannot be lost or posted for a
    // note that was not written.
    let books = books::statement();
    // Named in capitals so the tenant-boundary scan can see this is the SQL
    // sales publishes, not a caller's text.
    #[allow(non_snake_case)]
    let ORDER_CONFIRMED = xlarge_module_sales::published::order_confirmed_statement();
    let to = crate::published::customer_place(handle).await?;
    let (open, companies) = company::bound(handle);
    let writer = company::write_company(handle, None)?;
    let restricted = handle.company_scope().restricted;
    handle
        .guarded(format!(
            "LET $to = (SELECT VALUE id FROM stock_location WHERE code = $to_code LIMIT 1)[0];
             IF $to = NONE {{ THROW '{{\"code\":\"stock.no_customer_place\"}}' }};
             -- Cancelled since it was read: no note, and no number.
             {ORDER_CONFIRMED}
             IF !$order_confirmed {{
                 THROW '{{\"code\":\"stock.order_not_confirmed\",\"field\":\"order\"}}'
             }};
             {take}
             CREATE type::record('stock_delivery', $id) SET
                 code = $code, sales_order = type::record('sales_order', $order),
                 partner_name = $partner_name, shipped_on = $today,
                 by = type::record('app_user', $by),
                 carrier = IF ($carrier ?? NONE) = NONE THEN NONE
                           ELSE type::record('stock_carrier', $carrier) END,
                 tracking = IF ($tracking ?? NONE) = NONE THEN NONE ELSE $tracking END,
                 weight_kg = IF ($weight_kg ?? NONE) = NONE THEN NONE
                             ELSE <decimal>$weight_kg END,
                 parcels = IF ($parcels ?? NONE) = NONE THEN NONE ELSE <int>$parcels END;
             FOR $pick IN $picks {{
                 LET $product = type::record('product', $pick.product);
                 -- JSON's null is not NONE: a pick with no batch sends null.
                 LET $lot = IF ($pick.lot ?? NONE) = NONE THEN NONE
                            ELSE type::record('stock_lot', $pick.lot) END;
                 -- None is the product's default. A named size is that variant,
                 -- the same shelf the receipt wrote (spec 187).
                 LET $variant = IF ($pick.variant ?? NONE) = NONE THEN NONE
                                ELSE type::record('product_variant', $pick.variant) END;
                 LET $from = type::record('stock_location', $pick.location);
                 LET $qty = type::decimal($pick.qty);
                 -- The customer place sits on Ana depo. The move keeps the shelf's company.
                 LET $move_company = (SELECT VALUE warehouse.company FROM $from)[0]
                     ?? type::record('company', 'the');
                 -- The same check a hand move uses (spec 189): a restricted
                 -- person ships only the company they are working in.
                 IF $restricted = true AND record::id($move_company) != $writer {{
                     THROW '{{\"code\":\"identity.not_in_company\",\"field\":\"company\"}}'
                 }};
                 CREATE stock_move SET product = $product, variant = $variant, lot = $lot, location = $from,
                     company = $move_company,
                     qty = -$qty, reason = 'issue', count_checked = $check_count ?? NONE, reference = $code,
                     by = type::record('app_user', $by), moved_on = $today,
                     unit = type::record('uom', $pick.unit);
                 CREATE stock_move SET product = $product, variant = $variant, lot = $lot, location = $to,
                     company = $move_company,
                     qty = $qty, reason = 'issue', reference = $code,
                     by = type::record('app_user', $by), moved_on = $today,
                     unit = type::record('uom', $pick.unit);
                 CREATE stock_delivery_line SET
                     delivery = type::record('stock_delivery', $id), order_line = $pick.line,
                     position = $pick.position,
                     product = $product, lot = $lot, location = $from, qty = $qty,
                     description = $pick.description,
                     counts = IF $pick.set_counts THEN <decimal>$pick.counts ELSE NONE END;
                 LET $prior_hold = (UPDATE type::record('stock_reservation', $pick.reserve)
                     SET qty = math::max([0dec, qty - $qty]), at = time::now()
                     WHERE sales_order = type::record('sales_order', $order)
                       AND product = $product AND variant = $variant RETURN BEFORE)[0].qty ?? 0dec;
                 -- An old reservation may already exceed the sized stock.
                 -- Fulfilling that hold leaves the shortfall unchanged.
                 -- Anything extra must come from unreserved goods.
                 LET $held = math::sum(SELECT VALUE qty FROM stock_reservation
                    WHERE product = $product AND variant = $variant
                      AND (sales_order.company ?? type::record('company', 'the')) = $move_company);
                 IF $held > 0dec AND $qty > $prior_hold {{
                    -- A batch expired or past its removal day fulfils no
                    -- hold: what is left is what may still be shipped, as
                    -- the pick list counts it (`removal::may_ship`).
                    LET $removal_days = type::record('stock_item', $pick.product).removal_days;
                    LET $good_from = IF $removal_days = NONE OR $removal_days < 0 THEN $today
                        ELSE time::format(type::datetime($today + 'T00:00:00Z')
                            + duration::from_days($removal_days + 1), '%Y-%m-%d') END;
                    LET $left = math::sum(SELECT VALUE qty FROM stock_on_hand
                        WHERE product = $product AND variant = $variant AND owner = NONE
                          AND location.kind = 'internal'
                          AND (lot = NONE OR lot.expires_on = NONE OR lot.expires_on >= $good_from)
                          AND (location.warehouse.company ?? type::record('company', 'the')) = $move_company);
                    IF $left < $held {{
                        THROW '{{\"code\":\"stock.over_reserved\",\"field\":\"qty\",\"params\":{{\"asked\":\"'
                            + <string>$qty + '\",\"free\":\"' + <string>math::max([0dec, $left + $qty - $held]) + '\"}}}}'
                    }};
                 }};
             }};
             -- No line has shipped more than it may, counting the notes
             -- written by now and this one. Two notes at once both take a
             -- number from the series row, so the second is run again after
             -- the first has committed, and finds its lines here.
             FOR $limit IN $limits {{
                 LET $cap = type::decimal($limit.cap);
                 LET $shipped = math::sum(SELECT VALUE IF counts = NONE THEN qty ELSE counts END
                     FROM stock_delivery_line WHERE order_line = $limit.line);
                 IF $shipped > $cap {{
                     THROW '{{\"code\":\"stock.ships_more_than_ordered\",\"field\":\"qty\",'
                         + '\"params\":{{\"asked\":\"' + $limit.asked + '\",\"left\":\"'
                         + <string> math::max([0dec, $cap - $shipped + type::decimal($limit.asked)])
                         + '\"}}}}'
                 }};
             }};
             LET $books_document = 'delivery:' + $id;
             LET $books_reference = $code;
             LET $books_lines = SELECT record::id(product) AS product,
                     product.sku AS sku, product.name AS name,
                     <string> math::abs(qty) AS qty, <string> (0dec - value) AS cost
                 FROM stock_move_cost
                 WHERE company = type::record('company', $books_company) AND reference = $code AND reason = 'issue' AND qty < 0dec;
             -- With its sign: the last of a shelf can cost less than nothing.
             LET $books_amount = 0dec - <decimal> math::sum(SELECT VALUE value FROM stock_move_cost
                 WHERE company = type::record('company', $books_company) AND reference = $code AND reason = 'issue' AND qty < 0dec);
             {books};"
        ))
        .bind("id", id.clone())
        .bind("to_code", to)
        .bind("books_kind", books::kind::DELIVERY_COST)
        .bind("books_day", day)
        .bind("books_partner", Some(order.partner.clone()))
        .bind("books_company", order.company.clone())
        .bind("order", order.id.clone())
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("partner_name", order.partner_name.clone())
        .bind("today", day)
        .bind("check_count",check_count)
        .bind("by", ctx.principal().user.clone())
        .bind("picks", picks)
        .bind("limits", limits)
        .bind("carrier", carrier_id)
        .bind("tracking", tracking)
        .bind("weight_kg", weight_bind)
        .bind("parcels", parcels)
        .bind("writer", writer)
        .bind("restricted", restricted)
        .run()
        .await?;
    delivery(handle, &id).await
}

/// Ship what the pick list says, today.
pub async fn ship_order(ctx: &Ctx, id: &str) -> Result<Delivery> {
    ship_weighed(ctx, id, None, None).await
}

/// The same shipment, with the weight and the parcels a carrier is booked with.
pub async fn ship_weighed(
    ctx: &Ctx,
    id: &str,
    weight_kg: Option<Decimal>,
    parcels: Option<i64>,
) -> Result<Delivery> {
    ship_on(ctx, id, weight_kg, parcels, &ctx.today().to_string(), None).await
}

async fn ship_on(
    ctx: &Ctx,
    id: &str,
    weight_kg: Option<Decimal>,
    parcels: Option<i64>,
    day: &str,
    check_count: Option<bool>,
) -> Result<Delivery> {
    let handle = ctx.handle();
    // Choose actual shelves and serials after the previous note commits.
    let _turn = series::hold(handle).await;
    let order = order_named(handle, id).await?;
    let states = line_states(handle, &order).await?;
    let mut withheld = None;
    let (picks, limited) = pick_list(handle, &order, &states, day, &mut withheld).await?;
    if picks.is_empty() && limited {
        return Err(AppError::new("stock.all_held").on_field("order"));
    }
    if order.state == "confirmed"
        && picks.is_empty()
        && let Some(reason) = withheld
    {
        return Err(reason.on_field("order"));
    }
    if order.state == "confirmed"
        && picks.is_empty()
        && check_count.is_some()
        && let Some(sku) = states
            .iter()
            .find(|s| s.to_ship > Decimal::ZERO)
            .and_then(|s| s.sku.as_ref())
    {
        return Err(AppError::new("stock.no_stock_now")
            .with("sku", sku)
            .on_field("movedOn"));
    }
    ship(ctx, day, check_count, &order, picks, weight_kg, parcels).await
}

/// Ship one line by hand: the batch and shelf a person chose.
pub async fn ship_line(ctx: &Ctx, input: ShipLine) -> Result<Delivery> {
    ship_line_on(ctx, input, &ctx.today().to_string(), None).await
}

async fn ship_line_on(
    ctx: &Ctx,
    input: ShipLine,
    day: &str,
    check_count: Option<bool>,
) -> Result<Delivery> {
    let handle = ctx.handle();
    let _turn = series::hold(handle).await;
    let order_id = order_of_line(handle, &input.line).await?;
    let order = order_named(handle, &order_id).await?;
    let line = order
        .lines
        .iter()
        .find(|line| line.id == input.line)
        .ok_or_else(|| AppError::not_found("stock.no_such_order_line").on_field("line"))?;
    let (Some(product), Some(sku)) = (&line.product, &line.sku) else {
        return Err(AppError::new("stock.line_ships_nothing").on_field("line"));
    };
    if input.qty <= Decimal::ZERO {
        return Err(AppError::new("stock.quantity_must_be_positive").on_field("qty"));
    }
    let from = input.from.trim().to_string();
    let lot = input
        .lot
        .as_deref()
        .map(str::trim)
        .filter(|lot| !lot.is_empty());
    let shelf_variant =
        crate::actions::receipt_variant(handle, product, line.variant.as_deref()).await?;
    let shelves = on_shelves(
        handle,
        product,
        None,
        shelf_variant.as_deref(),
        &order.company,
        &mut None,
    )
    .await?;
    let found = shelves
        .iter()
        .find(|shelf| shelf.place.eq_ignore_ascii_case(&from) && shelf.lot.as_deref() == lot);
    let today = ctx.today().to_string();
    if day != today && found.is_none_or(|p| p.qty < input.qty) {
        let places = shelves
            .iter()
            .filter(|shelf| shelf.lot.as_deref() == lot)
            .map(|shelf| format!("{} ({})", shelf.place, shelf.qty.normalize()))
            .collect::<Vec<_>>();
        let code = if places.is_empty() {
            "stock.no_stock_now"
        } else {
            "stock.negative_on_day"
        };
        return Err(AppError::new(code)
            .with("sku", sku)
            .with("day", &today)
            .with("place", places.join(", "))
            .on_field("movedOn"));
    }
    let found = found
        .cloned()
        .ok_or_else(|| AppError::not_found("stock.not_on_that_shelf").on_field("from"))?;
    if let Some(lot) = lot {
        crate::published::check_batch_removal(handle, sku, lot, day).await?;
    }
    let pick = Pick {
        line: line.id.clone(),
        description: line.description.clone(),
        sku: sku.clone(),
        qty: input.qty,
        ..found
    };
    ship(ctx, day, check_count, &order, vec![pick], None, None)
        .await
        .map_err(|err| {
            if day != today
                && matches!(
                    err.code.as_str(),
                    "stock.would_go_negative" | "stock.lot_would_go_negative"
                )
            {
                AppError::new("stock.negative_on_day")
                    .with("sku", sku)
                    .with("day", today)
                    .with(
                        "place",
                        format!(
                            "{} ({})",
                            from,
                            err.params.get("available").map_or("0", String::as_str)
                        ),
                    )
                    .on_field("movedOn")
            } else {
                err
            }
        })
}

/// The order a line is on, through the line's own published read.
async fn order_of_line(handle: &Handle, line: &str) -> Result<String> {
    xlarge_module_sales::published::order_of_line(handle, line)
        .await?
        .ok_or_else(|| AppError::not_found("stock.no_such_order_line").on_field("line"))
}

/// One delivery note and its lines.
pub async fn delivery(handle: &Handle, id: &str) -> Result<Delivery> {
    #[derive(Deserialize, SurrealValue)]
    struct Head {
        id: String,
        code: String,
        sales_order: String,
        partner_name: String,
        shipped_on: String,
        carrier: Option<String>,
        tracking: Option<String>,
        weight_kg: Option<Decimal>,
        parcels: Option<i64>,
    }
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, code, record::id(sales_order) AS sales_order,
                    partner_name, shipped_on,
                    IF carrier = NONE THEN NONE ELSE carrier.code END AS carrier,
                    tracking ?? NONE AS tracking,
                    weight_kg ?? NONE AS weight_kg,
                    parcels ?? NONE AS parcels
                 FROM type::record('stock_delivery', $id)
                 WHERE {ORDER_IN};
             SELECT position, description, product.sku AS sku,
                    IF lot = NONE THEN NONE ELSE lot.code END AS lot,
                    location.code AS place, qty, product.unit.code AS unit
                 FROM stock_delivery_line
                 WHERE delivery = type::record('stock_delivery', $id) ORDER BY position",
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let head: Option<Head> = response.take(0).map_err(AppError::from)?;
    let head = head.ok_or_else(|| AppError::not_found("stock.no_such_delivery"))?;
    let lines: Vec<DeliveryLine> = response.take(1).map_err(AppError::from)?;
    let order_code = xlarge_module_sales::published::order_to_deliver(handle, &head.sales_order)
        .await?
        .map(|order| order.code)
        .unwrap_or_default();
    Ok(Delivery {
        order_ref: vec![DeliveryRef {
            id: head.sales_order.clone(),
            code: order_code.clone(),
            shipped_on: head.shipped_on.clone(),
        }],
        id: head.id,
        code: head.code,
        order: head.sales_order,
        order_code,
        partner_name: head.partner_name,
        shipped_on: head.shipped_on,
        carrier: head.carrier,
        tracking: head.tracking,
        weight_kg: head.weight_kg,
        parcels: head.parcels,
        lines,
    })
}

/// A delivery note as a printed document: its lines, and its heading.
pub async fn sheet(handle: &Handle, id: &str) -> Result<serde_json::Value> {
    let note = delivery(handle, id).await?;
    let line = |label: &str, value: String| serde_json::json!({ "label": label, "value": value });
    let mut heading = vec![
        line("stock.field.delivery_code", note.code.clone()),
        line("stock.field.customer", note.partner_name.clone()),
        line("stock.field.shipped_on", note.shipped_on.clone()),
        line("stock.field.order_code", note.order_code.clone()),
    ];
    if let Some(carrier) = note.carrier.clone() {
        heading.push(line("stock.field.carrier", carrier));
    }
    if let Some(tracking) = note.tracking.clone() {
        heading.push(line("stock.field.tracking", tracking));
    }
    if let Some(weight) = note.weight_kg {
        heading.push(line("stock.field.weight_kg", weight.to_string()));
    }
    if let Some(parcels) = note.parcels {
        heading.push(line("stock.field.parcels", parcels.to_string()));
    }
    Ok(serde_json::json!({
        "rows": note.lines,
        "printed": {
            "heading": heading,
            "closing": [],
        },
    }))
}

/// A page of delivery notes, newest first. A note is its order's company
/// (spec 189): another company's customer name is not on this list.
pub async fn deliveries(handle: &Handle, page: Page) -> Result<Listing<DeliveryRef>> {
    // `$stock_open`, not `$xl_open`: a paged read that names `$xl_open` runs
    // on the company session, which cannot see the other company's order, so
    // the note would read as the first company and the customer name would
    // leak (spec 189).
    let mut filter = vec![crate::ORDER_PAGE];
    if page.searched().is_some() {
        filter.push(
            "(fn::fold_key(code) CONTAINS fn::fold_key($query) \
            OR fn::fold_key(partner_name) CONTAINS fn::fold_key($query))",
        );
    }
    let mut binds = page.query_binds();
    binds.extend(crate::page_company_binds(handle));
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "stock_delivery",
            fields: "record::id(id) AS id, code, shipped_on",
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &filter,
        },
        &page,
        binds,
        |row: &DeliveryRef| Cursor::by_id(row.id.clone()),
    )
    .await
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "stock.order_delivery",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "What is reserved, to pick and shipped for one sales order",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let of: OfOrder = xlarge_platform::wire::read(input)?;
                    let delivery = view(ctx.handle(), &of.order, &ctx.today().to_string()).await?;
                    let choices =
                        crate::carriers::choices(&ctx, &delivery.state, &delivery.order).await?;
                    let mut value = out(&delivery)?;
                    value["canCharge"] = (!choices.is_empty()).into();
                    value["carriers"] = out(&choices)?;
                    crate::actions::with_places(&ctx, value).await
                })
            },
        },
        ActionDef {
            name: "stock.reserve_order",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Hold for a confirmed sales order what the shelves have free",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let of: OfOrder = xlarge_platform::wire::read(input)?;
                    out(&reserve_order(ctx.handle(), &of.order, &ctx.today().to_string()).await?)
                })
            },
        },
        ActionDef {
            name: "stock.ship_order",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Ship what the pick list says for a sales order, with a delivery note",
            personal: &[],
            handler: |ctx, mut input| {
                Box::pin(async move {
                    let (day, check_count) =
                        crate::published::movement_day(&ctx, &mut input).await?;
                    let of: ShipOrder = xlarge_platform::wire::read(input)?;
                    out(
                        &ship_on(&ctx, &of.order, of.weight_kg, of.parcels, &day, check_count)
                            .await?,
                    )
                })
            },
        },
        ActionDef {
            name: "stock.ship_line",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Ship one sales order line from a chosen batch and shelf, with a delivery note",
            personal: &[],
            handler: |ctx, mut input| {
                Box::pin(async move {
                    let (day, check_count) =
                        crate::published::movement_day(&ctx, &mut input).await?;
                    let input: ShipLine = xlarge_platform::wire::read(input)?;
                    out(&ship_line_on(&ctx, input, &day, check_count).await?)
                })
            },
        },
        ActionDef {
            name: "stock.delivery",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One delivery note and its lines",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    crate::actions::with_places(&ctx, out(&delivery(ctx.handle(), &at.id).await?)?)
                        .await
                })
            },
        },
        ActionDef {
            name: "stock.delivery_sheet",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "A delivery note as a printed document",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    sheet(ctx.handle(), &at.id).await
                })
            },
        },
        ActionDef {
            name: "stock.deliveries",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of delivery notes, newest first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input)?;
                    out(&deliveries(ctx.handle(), page).await?)
                })
            },
        },
    ]
}

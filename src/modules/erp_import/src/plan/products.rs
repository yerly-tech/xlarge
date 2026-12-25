use std::collections::BTreeSet;

use xlarge_module_products::published::by_sku_or_barcode;
use xlarge_module_uom::published::unit_by_code;
use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;

use crate::sheet::Table;

use super::{
    CREATE, Headers, LEAVE, Part, ProductDraft, REFUSE, blank, cell, done, fingerprint, fold,
    fold_key, remembered,
};

pub async fn products(handle: &Handle, table: &Table, file: &str) -> Result<Part> {
    let headers = Headers::new(&table.headers);
    let external = headers.require(&["externalid", "id"], "externalId")?;
    let sku = headers.require(&["internalreference", "defaultcode"], "sku")?;
    let name = headers.require(&["name"], "name")?;
    let barcode = headers.find(&["barcode"]);
    let hs = headers.find(&["hscode"]);
    let kind = headers.require(&["producttype"], "productType")?;
    let unit = headers.require(&["unitofmeasure"], "unit")?;
    let mut part = Part {
        unmapped: headers.unmapped(
            "products",
            file,
            &[
                "externalid",
                "id",
                "internalreference",
                "defaultcode",
                "name",
                "barcode",
                "producttype",
                "unitofmeasure",
                "hscode",
            ],
        ),
        ..Part::default()
    };
    let mut seen = BTreeSet::new();
    let mut skus = BTreeSet::new();
    let mut barcodes = BTreeSet::new();
    for (index, cells) in table.rows.iter().enumerate() {
        let at = (index + 2) as u32;
        let id = cell(cells, external);
        if id.is_empty() {
            part.rows.push(done(
                "products",
                file,
                at,
                "",
                REFUSE,
                Some(("externalId", "erp_import.no_external_id")),
                None,
            ));
            continue;
        }
        if !seen.insert(id.to_string()) {
            part.rows.push(done(
                "products",
                file,
                at,
                id,
                REFUSE,
                Some(("externalId", "erp_import.duplicate_row")),
                None,
            ));
            continue;
        }
        let sku_cell = cell(cells, sku);
        if sku_cell.is_empty() {
            part.rows.push(done(
                "products",
                file,
                at,
                id,
                REFUSE,
                Some(("sku", "erp_import.no_sku")),
                None,
            ));
            continue;
        }
        if cell(cells, name).is_empty() {
            part.rows.push(done(
                "products",
                file,
                at,
                id,
                REFUSE,
                Some(("name", "field.required")),
                None,
            ));
            continue;
        }
        let hs_cell = cell(cells, hs);
        if !hs_cell.is_empty()
            && (hs_cell.len() != 12 || !hs_cell.chars().all(|c| c.is_ascii_digit()))
        {
            part.rows.push(done(
                "products",
                file,
                at,
                id,
                REFUSE,
                Some(("customsCode", "erp_import.bad_hs_code")),
                None,
            ));
            continue;
        }
        let Some(kind_name) = product_kind(cell(cells, kind)) else {
            part.rows.push(done(
                "products",
                file,
                at,
                id,
                REFUSE,
                Some(("productType", "erp_import.unknown_type")),
                None,
            ));
            continue;
        };
        let Some(unit_code) = unit_of(cell(cells, unit)) else {
            part.rows.push(done(
                "products",
                file,
                at,
                id,
                REFUSE,
                Some(("unit", "erp_import.unknown_unit")),
                None,
            ));
            continue;
        };
        if unit_by_code(handle, unit_code).await?.is_none() {
            part.rows.push(done(
                "products",
                file,
                at,
                id,
                REFUSE,
                Some(("unit", "products.no_such_unit")),
                None,
            ));
            continue;
        }
        let sku_key = fold_key(handle, sku_cell).await?;
        let name_cell = cell(cells, name);
        let barcode_cell = cell(cells, barcode);
        let barcode_key = if barcode_cell.is_empty() {
            None
        } else {
            Some(fold_key(handle, barcode_cell).await?)
        };
        let mark = fingerprint(&[
            ("sku", sku_cell),
            ("name", name_cell),
            ("barcode", barcode_cell),
            ("kind", kind_name),
            ("unit", unit_code),
            ("hs", hs_cell),
        ]);
        match remembered(handle, "product", id).await? {
            Some(stored) if stored == mark => {
                hold(&mut skus, &mut barcodes, &sku_key, &barcode_key);
                part.skus.insert(id.to_string(), sku_cell.to_string());
                part.rows
                    .push(done("products", file, at, id, LEAVE, None, None));
            }
            Some(_) => {
                hold(&mut skus, &mut barcodes, &sku_key, &barcode_key);
                part.rows.push(done(
                    "products",
                    file,
                    at,
                    id,
                    REFUSE,
                    Some(("", "erp_import.disagrees")),
                    None,
                ));
            }
            None => {
                if skus.contains(&sku_key) || !by_sku_or_barcode(handle, sku_cell).await?.is_empty()
                {
                    part.rows.push(done(
                        "products",
                        file,
                        at,
                        id,
                        REFUSE,
                        Some(("sku", "erp_import.sku_taken")),
                        None,
                    ));
                    continue;
                }
                if let Some(key) = &barcode_key
                    && (barcodes.contains(key)
                        || !by_sku_or_barcode(handle, barcode_cell).await?.is_empty())
                {
                    part.rows.push(done(
                        "products",
                        file,
                        at,
                        id,
                        REFUSE,
                        Some(("barcode", "products.barcode_taken")),
                        None,
                    ));
                    continue;
                }
                hold(&mut skus, &mut barcodes, &sku_key, &barcode_key);
                part.skus.insert(id.to_string(), sku_cell.to_string());
                part.rows
                    .push(done("products", file, at, id, CREATE, None, None));
                part.products.push(ProductDraft {
                    external_id: id.to_string(),
                    sku: sku_cell.to_string(),
                    name: name_cell.to_string(),
                    barcode: blank(barcode_cell),
                    customs_code: blank(hs_cell),
                    kind: kind_name.to_string(),
                    unit: unit_code.to_string(),
                    fingerprint: mark,
                });
            }
        }
    }
    Ok(part)
}

fn product_kind(cell: &str) -> Option<&'static str> {
    match fold(cell).as_str() {
        "storableproduct" | "product" => Some("stocked"),
        "consumable" | "consu" => Some("consumable"),
        "service" => Some("service"),
        _ => None,
    }
}

fn unit_of(cell: &str) -> Option<&'static str> {
    match fold(cell).as_str() {
        "units" | "unit" | "pcs" | "adet" => Some("PCS"),
        "kg" | "kilogram" => Some("KG"),
        "g" | "gram" => Some("G"),
        "t" | "ton" | "tonne" => Some("TON"),
        "l" | "litre" | "liter" => Some("L"),
        "ml" | "millilitre" | "milliliter" => Some("ML"),
        "m" | "metre" | "meter" => Some("M"),
        "cm" => Some("CM"),
        "h" | "hour" | "hours" => Some("H"),
        _ => None,
    }
}

fn hold(
    skus: &mut BTreeSet<String>,
    barcodes: &mut BTreeSet<String>,
    sku_key: &str,
    barcode_key: &Option<String>,
) {
    skus.insert(sku_key.to_string());
    if let Some(key) = barcode_key {
        barcodes.insert(key.clone());
    }
}

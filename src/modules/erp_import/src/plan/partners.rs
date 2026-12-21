use std::collections::BTreeSet;

use rust_decimal::Decimal;
use xlarge_module_partners::published::tax_number_checked;
use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;

use crate::sheet::Table;

use super::{
    CREATE, Headers, LEAVE, Part, PartnerDraft, REFUSE, SKIP, blank, cell, done, fingerprint,
    flag_of, is_email, remembered,
};

pub async fn partners(handle: &Handle, table: &Table, file: &str) -> Result<Part> {
    let headers = Headers::new(&table.headers);
    let external = headers.require(&["externalid", "id"], "externalId")?;
    let name = headers.require(&["name"], "name")?;
    let tax = headers.find(&["taxid", "vat"]);
    let email = headers.find(&["email"]);
    let customer = headers.find(&["customer"]);
    let supplier = headers.find(&["supplier"]);
    let customer_rank = headers.find(&["customerrank"]);
    let supplier_rank = headers.find(&["supplierrank"]);
    let parent = headers.find(&["relatedcompany/externalid"]);
    let phone = headers.find(&["phone"]);
    let street = headers.find(&["street"]);
    let city = headers.find(&["city"]);
    let e_invoice_col = headers.find(&["e-invoice", "einvoice"]);
    let mut part = Part {
        unmapped: headers.unmapped(
            "partners",
            file,
            &[
                "externalid",
                "id",
                "name",
                "taxid",
                "vat",
                "email",
                "phone",
                "street",
                "city",
                "customer",
                "supplier",
                "customerrank",
                "supplierrank",
                "relatedcompany/externalid",
                "e-invoice",
                "einvoice",
            ],
        ),
        ..Part::default()
    };
    let mut seen = BTreeSet::new();
    for (index, cells) in table.rows.iter().enumerate() {
        let at = (index + 2) as u32;
        let id = cell(cells, external);
        if !cell(cells, parent).is_empty() {
            part.rows.push(done(
                "partners",
                file,
                at,
                id,
                SKIP,
                Some(("", "erp_import.child_contact")),
                None,
            ));
            continue;
        }
        if id.is_empty() {
            part.rows.push(done(
                "partners",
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
                "partners",
                file,
                at,
                id,
                REFUSE,
                Some(("externalId", "erp_import.duplicate_row")),
                None,
            ));
            continue;
        }
        if cell(cells, name).is_empty() {
            part.rows.push(done(
                "partners",
                file,
                at,
                id,
                REFUSE,
                Some(("name", "field.required")),
                None,
            ));
            continue;
        }
        let tax_cell = cell(cells, tax);
        if !tax_cell.is_empty()
            && let Err(err) = tax_number_checked(Some(tax_cell.to_string()))
        {
            let field = err.field.unwrap_or_else(|| "taxNumber".to_string());
            let code = err.code;
            part.rows.push(done(
                "partners",
                file,
                at,
                id,
                REFUSE,
                Some((field.as_str(), code.as_str())),
                None,
            ));
            continue;
        }
        let mail = cell(cells, email);
        if !mail.is_empty() && !is_email(handle, mail).await? {
            part.rows.push(done(
                "partners",
                file,
                at,
                id,
                REFUSE,
                Some(("email", "field.not_an_email")),
                None,
            ));
            continue;
        }
        let customer = match side(
            cell(cells, customer),
            cell(cells, customer_rank),
            "customer",
        ) {
            Ok(value) => value,
            Err(field) => {
                part.rows.push(done(
                    "partners",
                    file,
                    at,
                    id,
                    REFUSE,
                    Some((field, "erp_import.not_a_flag")),
                    None,
                ));
                continue;
            }
        };
        let supplier = match side(
            cell(cells, supplier),
            cell(cells, supplier_rank),
            "supplier",
        ) {
            Ok(value) => value,
            Err(field) => {
                part.rows.push(done(
                    "partners",
                    file,
                    at,
                    id,
                    REFUSE,
                    Some((field, "erp_import.not_a_flag")),
                    None,
                ));
                continue;
            }
        };
        if !customer && !supplier {
            part.rows.push(done(
                "partners",
                file,
                at,
                id,
                REFUSE,
                Some(("customer", "erp_import.not_a_customer_or_supplier")),
                None,
            ));
            continue;
        }
        let kind = match (customer, supplier) {
            (true, true) => "both",
            (false, true) => "supplier",
            _ => "customer",
        };
        let name_cell = cell(cells, name);
        let phone_cell = cell(cells, phone);
        let street_cell = cell(cells, street);
        let city_cell = cell(cells, city);
        // Absent column: the fingerprint stays what a file without it hashed,
        // and the partner's flag is left unset.
        let e_invoice = if e_invoice_col.is_none() {
            None
        } else {
            match flag_of(cell(cells, e_invoice_col)) {
                Ok(value) => Some(value.unwrap_or(false)),
                Err(()) => {
                    part.rows.push(done(
                        "partners",
                        file,
                        at,
                        id,
                        REFUSE,
                        Some(("eInvoice", "erp_import.not_a_flag")),
                        None,
                    ));
                    continue;
                }
            }
        };
        let e_text = match e_invoice {
            Some(true) => "yes",
            Some(false) => "no",
            None => "",
        };
        let mut pairs = vec![
            ("name", name_cell),
            ("tax", tax_cell),
            ("email", mail),
            ("phone", phone_cell),
            ("address", street_cell),
            ("city", city_cell),
            ("kind", kind),
        ];
        if e_invoice.is_some() {
            pairs.push(("eInvoice", e_text));
        }
        let mark = fingerprint(&pairs);
        match remembered(handle, "partner", id).await? {
            Some(stored) if stored == mark => {
                part.rows
                    .push(done("partners", file, at, id, LEAVE, None, None));
            }
            Some(_) => {
                part.rows.push(done(
                    "partners",
                    file,
                    at,
                    id,
                    REFUSE,
                    Some(("", "erp_import.disagrees")),
                    None,
                ));
            }
            None => {
                part.rows
                    .push(done("partners", file, at, id, CREATE, None, None));
                part.partners.push(PartnerDraft {
                    external_id: id.to_string(),
                    name: name_cell.to_string(),
                    kind: kind.to_string(),
                    tax_number: blank(tax_cell),
                    email: blank(mail),
                    phone: blank(phone_cell),
                    address: blank(street_cell),
                    city: blank(city_cell),
                    e_invoice,
                    fingerprint: mark,
                });
            }
        }
    }
    Ok(part)
}

fn side(flag: &str, rank: &str, field: &'static str) -> std::result::Result<bool, &'static str> {
    let flagged = flag_of(flag).map_err(|()| field)?;
    let ranked = if rank.is_empty() {
        false
    } else {
        let Ok(value) = Decimal::from_str_exact(rank) else {
            return Err(field);
        };
        value > Decimal::ZERO
    };
    Ok(flagged.unwrap_or(false) || ranked)
}

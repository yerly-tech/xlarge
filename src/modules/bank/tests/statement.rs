//! Statement files and reconciliation rules (spec 178).

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_bank::model::{NewAccount, NewLine, NewRule, RuleChange};
use xlarge_module_bank::{banking, reconcile, statement};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

struct World {
    ctx: Ctx,
    handle: Handle,
    partner: String,
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

async fn ready() -> Result<World> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_currency::migrate(&handle).await?;
    xlarge_module_currency::actions::seed(&handle).await?;
    xlarge_module_accounting::migrate(&handle).await?;
    xlarge_module_accounting::ledger::seed(&handle).await?;
    xlarge_module_bank::migrate(&handle).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "owner@example.com", "a long enough password").await?;
    let ctx = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    let partner = xlarge_module_partners::actions::create(
        &handle,
        // turkish-on-purpose: a partner with a Turkish name
        serde_json::from_value(json!({ "name": "Kiracı A.Ş.", "kind": "supplier" }))
            .expect("a partner"),
    )
    .await?
    .id;
    xlarge_module_bank::banking::add_account(
        &ctx,
        NewAccount {
            name: "Main".into(),
            bank: "Ziraat".into(),
            iban: "TR330006100519786457841326".into(),
            currency: None,
            ledger_account: "102".into(),
        },
    )
    .await?;
    Ok(World {
        ctx,
        handle,
        partner,
    })
}

// turkish-on-purpose: a statement in Turkish, whose capital dotted I has to fold
const CSV: &str = "\
day,amount,description,balance,id
2026-11-01,10.005,KİRA ÖDEMESİ,100.00,R1
2026-11-02,-12.00,MASRAF,,
";

#[tokio::test]
async fn a_file_loads_lines_rounds_half_up_and_a_second_load_adds_nothing() -> Result<()> {
    let world = ready().await?;
    let first = statement::import(&world.ctx, "TR330006100519786457841326", "csv", CSV).await?;
    assert_eq!(first.added, 2);
    assert_eq!(first.skipped, 0);
    assert_eq!(first.lines[0].amount, d("10.01"));
    assert_eq!(first.lines[0].direction, "in");
    // turkish-on-purpose: a statement in Turkish, whose capital dotted I has to fold
    assert_eq!(first.lines[0].description, "KİRA ÖDEMESİ");
    assert_eq!(first.lines[1].direction, "out");
    assert_eq!(first.lines[1].amount, d("12.00"));

    let again = statement::import(&world.ctx, "Main", "csv", CSV).await?;
    assert_eq!(again.added, 0);
    assert_eq!(again.skipped, 2);

    let wrong = statement::import(
        &world.ctx,
        "Main",
        "camt.053",
        r#"<Document><BkToCstmrStmt><Stmt>
            <Acct><Id><IBAN>DE89370400440532013000</IBAN></Id></Acct>
            <Ntry><Amt Ccy="EUR">1.00</Amt><CdtDbtInd>CRDT</CdtDbtInd>
            <BookgDt><Dt>2026-11-03</Dt></BookgDt></Ntry>
            </Stmt></BkToCstmrStmt></Document>"#,
    )
    .await;
    assert_eq!(
        wrong.expect_err("another account").code,
        "bank.statement_account"
    );
    Ok(())
}

#[tokio::test]
async fn a_typed_line_and_the_same_file_line_share_one_identity() -> Result<()> {
    let world = ready().await?;
    banking::add_line(
        &world.ctx,
        NewLine {
            account: "Main".into(),
            bank_id: None,
            day: "2026-11-01".into(),
            amount: d("10.005"),
            direction: None,
            // turkish-on-purpose: a statement in Turkish, whose capital dotted I has to fold
            description: Some("KİRA ÖDEMESİ".into()),
            counterparty: None,
            balance: Some(d("100")),
        },
    )
    .await?;
    let loaded = statement::import(
        &world.ctx,
        "Main",
        "csv",
        "day,amount,description,balance,id\n2026-11-01,10.005,KİRA ÖDEMESİ,100.00,\n",
    )
    .await?;
    assert_eq!(loaded.added, 0);
    assert_eq!(loaded.skipped, 1);
    Ok(())
}

#[tokio::test]
async fn a_rule_proposes_the_account_and_the_partner_and_a_person_confirms() -> Result<()> {
    let world = ready().await?;
    let loaded = statement::import(&world.ctx, "Main", "csv", CSV).await?;
    let rent = &loaded.lines[0];
    let fee = &loaded.lines[1];

    let broad = reconcile::add(
        &world.ctx,
        NewRule {
            name: "Rent".into(),
            text: Some("kira".into()),
            amount: None,
            direction: Some("in".into()),
            account: "770".into(),
            partner: Some(world.partner.clone()),
        },
    )
    .await?;
    let exact = reconcile::add(
        &world.ctx,
        NewRule {
            name: "Rent exact".into(),
            text: Some("kira".into()),
            amount: Some(d("10.01")),
            direction: None,
            account: "770".into(),
            partner: Some(world.partner.clone()),
        },
    )
    .await?;
    let bare = reconcile::add(
        &world.ctx,
        NewRule {
            name: "Anything".into(),
            text: None,
            amount: None,
            direction: None,
            account: "770".into(),
            partner: None,
        },
    )
    .await;
    assert_eq!(
        bare.expect_err("a rule with no mark").code,
        "bank.rule_needs_a_mark"
    );

    let proposed = reconcile::proposals(&world.ctx, &rent.id).await?;
    assert_eq!(proposed[0].rule, exact.id);
    assert_eq!(proposed[0].account, "770");
    assert_eq!(proposed[0].partner.as_deref(), Some(world.partner.as_str()));
    assert!(proposed.iter().any(|row| row.rule == broad.id));
    assert!(reconcile::proposals(&world.ctx, &fee.id).await?.is_empty());

    let confirmed = reconcile::confirm(
        &world.ctx,
        &format!("{}#{}", rent.id, exact.id),
        rent.version,
    )
    .await?;
    assert_eq!(confirmed.account, "770");
    assert_eq!(confirmed.partner.as_deref(), Some(world.partner.as_str()));
    assert_eq!(
        xlarge_module_bank::banking::line(&world.handle, &rent.id)
            .await?
            .state,
        "open"
    );
    let again = reconcile::confirm(
        &world.ctx,
        &format!("{}#{}", rent.id, exact.id),
        rent.version,
    )
    .await?;
    assert_eq!(again.id, confirmed.id);
    let other = reconcile::confirm(
        &world.ctx,
        &format!("{}#{}", rent.id, broad.id),
        rent.version,
    )
    .await;
    assert_eq!(
        other.expect_err("one confirmation").code,
        "bank.rule_already_confirmed"
    );

    // Two confirms that both passed the read meet on the line's one row.
    let loaded = statement::import(
        &world.ctx,
        "Main",
        "csv",
        // turkish-on-purpose: a statement in Turkish, whose capital dotted I has to fold
        "day,amount,description,balance,id\n2026-11-04,10.005,KİRA,40.00,R2\n",
    )
    .await?;
    let line = &loaded.lines[0];
    reconcile::overlap_for_test(true);
    let exact_proposal = format!("{}#{}", line.id, exact.id);
    let broad_proposal = format!("{}#{}", line.id, broad.id);
    let (one, two) = tokio::join!(
        reconcile::confirm(&world.ctx, &exact_proposal, line.version),
        reconcile::confirm(&world.ctx, &broad_proposal, line.version),
    );
    reconcile::overlap_for_test(false);
    let mut outcomes = [one, two];
    outcomes.sort_by_key(|outcome| outcome.is_err());
    assert!(outcomes[0].is_ok(), "{outcomes:?}");
    let err = outcomes[1].as_ref().unwrap_err();
    assert_eq!(err.code, "bank.rule_already_confirmed");

    reconcile::update(
        &world.ctx,
        RuleChange {
            id: broad.id.clone(),
            version: broad.version,
            name: broad.name.clone(),
            text: broad.text.clone(),
            amount: broad.amount,
            direction: broad.direction.clone(),
            account: broad.account.clone(),
            partner: broad.partner.clone(),
            archived: true,
        },
    )
    .await?;
    assert!(
        reconcile::list(&world.handle)
            .await?
            .iter()
            .all(|rule| rule.id != broad.id)
    );
    Ok(())
}

const IBAN: &str = "TR330006100519786457841326";

/// The example statement of a public Turkish bank guide, line for line, with
/// a made-up payee and account numbers. Every reference is a filler, one line
/// has no `:86:`, and the closing balance is what its lines come to: the
/// guide prints a smaller one.
const GUIDE: &str = "\
:20:1000000000000001
:25:TR330006100519786457841326
:28C:00001/001
:60F:C180309TRY26741,88
:61:180309CY125128,00NDDB9999999999
:86:1753Z00078 KUL.AKTARIM -SB:1753-HSPNO:100000000 5452-DVZ:TRY/ATMKU
RUM:ORNEK-ORNEK KURUM
:61:180309CY691,00NDDB9999999999
:86:1753Z00094 KUL.AKTARIM -SB:1753-HSPNO:100000000 5452-DVZ:TRY/SUBEK
URUM:ORNEK-ORNEK KURUM
:61:180309CY23359,50NDDB9999999999
:86:1753Z00113 KUL.AKTARIM -SB:1753-HSPNO:100000000 5452-DVZ:TRY/OPERA
SYON MERKEZIKURUM:ORNEK-ORNEK KURUM
:61:180309CY256378,87NDDB9999999999
:86:1753Z00125 KUL.AKTARIM -SB:1753-HSPNO:100000000 5452-DVZ:TRY/MOBIL
KURUM:ORNEK-ORNEK KURUM
:61:180309CY51453,47NDDB9999999999
:86:1753Z00126 KUL.AKTARIM -SB:1753-HSPNO:100000000 5452-DVZ:TRY/OTOMA
TIKKURUM:ORNEK-ORNEK KURUM
:61:180309CY141991,12NDDB9999999999
:86:1753Z00127 KUL.AKTARIM -SB:1753-HSPNO:100000000 5452-DVZ:TRY/WEB S
ERVISKURUM:ORNEK-ORNEK KURUM
:61:180309CY60,00NDDB9999999999
:86:1753Z00146 KUL.AKTARIM -SB:1753-HSPNO:100000000 5452-DVZ:TRY/WAP
KURUM:ORNEK-ORNEK KURUM
:61:180309CY116161,53NDDB9999999999
:86:1753Z00178 KUL.AKTARIM -SB:1753-HSPNO:100000000 5452-DVZ:TRY/INTER
NETKURUM:ORNEK-ORNEK KURUM
:61:180309CY43748,00NDDB9999999999
:86:1753Z00179 KUL.AKTARIM -SB:1753-HSPNO:100000000 5452-DVZ:TRY/KREDI
KARTIKURUM:ORNEK-ORNEK KURUM
:61:180309CY76,00NDDB9999999999
FATURA ODEMESI EK:1 FATURA/000000000000000000000000/00000000001
:61:180309DY24,10NMSCNONREF
:86:1753F00037 EFT MESAJ UCRETI TUTARI
:62F:C180309TRY785765,27
";

async fn mt940(world: &World, text: &str) -> Result<statement::ImportResult> {
    statement::import(&world.ctx, "Main", "mt940", text).await
}

/// One `:61:` with its `:86:`: `261101`, `C100,00NTRFNONREF`, words.
fn entry(day: &str, rest: &str, words: &str) -> String {
    format!(":61:{day}{rest}\n:86:{words}\n")
}

fn file(entries: &[String]) -> String {
    format!(":20:START\n:25:{IBAN}\n{}", entries.concat())
}

#[tokio::test]
async fn a_guide_s_file_of_filler_references_loads_once() -> Result<()> {
    let world = ready().await?;
    let first = mt940(&world, GUIDE).await?;
    assert_eq!((first.added, first.skipped), (11, 0));
    assert_eq!(first.lines[0].amount, d("125128.00"));
    assert_eq!(first.lines[10].direction, "out");
    assert!(
        first.lines[9].description.contains("FATURA ODEMESI"),
        "{}",
        first.lines[9].description
    );
    let again = mt940(&world, GUIDE).await?;
    assert_eq!((again.added, again.skipped), (0, 11));
    Ok(())
}

#[tokio::test]
async fn the_next_day_s_line_with_the_same_filler_lands() -> Result<()> {
    for filler in [
        "NONREF",
        "nonref",
        "NONREF//0",
        "NONREF//NONREF",
        "0",
        "0000000000",
        "9999999999",
        "//0",
    ] {
        let world = ready().await?;
        let monday = file(&[entry("261102", &format!("C100,00NTRF{filler}"), "HAVALE")]);
        let tuesday = file(&[entry("261103", &format!("C250,00NTRF{filler}"), "HAVALE")]);
        for (text, added, skipped) in [(&monday, 1, 0), (&tuesday, 1, 0), (&monday, 0, 1)] {
            let loaded = mt940(&world, text).await?;
            assert_eq!((loaded.added, loaded.skipped), (added, skipped), "{filler}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn two_equal_payments_on_one_day_both_land_once() -> Result<()> {
    for reference in ["NONREF", "NONREF//1012"] {
        let world = ready().await?;
        let one = entry("261102", &format!("C100,00NTRF{reference}"), "HAVALE");
        let text = file(&[one.clone(), one]);
        let first = mt940(&world, &text).await?;
        assert_eq!((first.added, first.skipped), (2, 0), "{reference}");
        let again = mt940(&world, &text).await?;
        assert_eq!((again.added, again.skipped), (0, 2), "{reference}");
    }
    Ok(())
}

/// A constant that does not look like one (a loan's number) is told by the
/// line it is on, whether it repeats in one file or from one file to the next.
#[tokio::test]
async fn a_reference_that_repeats_is_no_reference() -> Result<()> {
    let world = ready().await?;
    let monday = entry("261102", "C100,00NTRFNONREF//1012", "A");
    let tuesday = entry("261103", "C250,00NTRFNONREF//1012", "B");
    let wednesday = entry("261104", "D40,00NTRFNONREF//1012", "C");
    let loads = [
        (vec![&monday], 1, 0),
        (vec![&tuesday], 1, 0),
        (vec![&monday, &tuesday], 0, 2),
        (vec![&monday, &tuesday, &wednesday], 1, 2),
        (vec![&wednesday], 0, 1),
        (vec![&tuesday], 0, 1),
    ];
    for (at, (entries, added, skipped)) in loads.into_iter().enumerate() {
        let entries: Vec<String> = entries.into_iter().cloned().collect();
        let loaded = mt940(&world, &file(&entries)).await?;
        assert_eq!((loaded.added, loaded.skipped), (added, skipped), "{at}");
    }
    Ok(())
}

#[tokio::test]
async fn a_real_reference_is_still_the_line_s_own() -> Result<()> {
    let world = ready().await?;
    let first = mt940(
        &world,
        &file(&[entry("261102", "C100,00NTRFREF1//BANK1", "KIRA")]),
    )
    .await?;
    assert_eq!(first.lines[0].bank_id.as_deref(), Some("BANK1"));
    // The bank words it differently the second time: the same line.
    let again = mt940(
        &world,
        &file(&[entry("261102", "C100,00NTRFREF1//BANK1", "KIRA ODEMESI")]),
    )
    .await?;
    assert_eq!((again.added, again.skipped), (0, 1));
    // The bank's side is a filler and the customer's is not.
    let own = mt940(
        &world,
        &file(&[entry("261103", "C100,00NTRFINV-7//0", "KIRA")]),
    )
    .await?;
    assert_eq!(own.lines[0].bank_id.as_deref(), Some("INV-7"));
    Ok(())
}

/// A file of one line loaded before fillers were known left the filler as the
/// line's id. The same file does not add that line again.
#[tokio::test]
async fn a_line_recorded_under_a_filler_is_known() -> Result<()> {
    let world = ready().await?;
    let recorded = NewLine {
        account: "Main".into(),
        bank_id: Some("0".into()),
        day: "2026-11-02".into(),
        amount: d("100"),
        direction: Some("in".into()),
        description: Some("HAVALE".into()),
        counterparty: None,
        balance: None,
    };
    banking::add_line(&world.ctx, recorded).await?;
    let one = entry("261102", "C100,00NTRFNONREF//0", "HAVALE");
    let same = mt940(&world, &file(std::slice::from_ref(&one))).await?;
    assert_eq!((same.added, same.skipped), (0, 1));
    let two = mt940(&world, &file(&[one.clone(), one])).await?;
    assert_eq!((two.added, two.skipped), (1, 1));
    Ok(())
}

#[tokio::test]
async fn a_filler_in_a_spreadsheet_or_an_xml_file_is_no_reference_either() -> Result<()> {
    let world = ready().await?;
    let csv = |day: &str, amount: &str| {
        format!("day,amount,description,id\n2026-11-{day},{amount},HAVALE,NONREF\n")
    };
    let camt = |day: &str, amount: &str| {
        format!(
            "<Document><Stmt><Ntry><Amt>{amount}</Amt><CdtDbtInd>CRDT</CdtDbtInd>\
             <BookgDt><Dt>2026-11-{day}</Dt></BookgDt><AcctSvcrRef>NOTPROVIDED</AcctSvcrRef>\
             </Ntry></Stmt></Document>"
        )
    };
    for (format, text) in [
        ("csv", csv("02", "100")),
        ("csv", csv("03", "250")),
        ("camt.053", camt("04", "100")),
        ("camt.053", camt("05", "250")),
    ] {
        let first = statement::import(&world.ctx, "Main", format, &text).await?;
        assert_eq!((first.added, first.skipped), (1, 0), "{text}");
        let again = statement::import(&world.ctx, "Main", format, &text).await?;
        assert_eq!((again.added, again.skipped), (0, 1), "{text}");
    }
    Ok(())
}

/// The running balance tells apart what one constant in the id column cannot.
#[tokio::test]
async fn a_spreadsheet_s_constant_id_is_told_by_the_balance() -> Result<()> {
    let world = ready().await?;
    let head = "day,amount,description,balance,id\n";
    let monday = "2026-11-02,100,HAVALE,1100,K-17\n";
    let tuesday = "2026-11-03,100,HAVALE,1200,K-17\n";
    let loads = [
        (format!("{head}{monday}{monday}{tuesday}"), 2, 1),
        (format!("{head}{tuesday}"), 0, 1),
        (format!("{head}{monday}{tuesday}"), 0, 2),
    ];
    for (text, added, skipped) in loads {
        let loaded = statement::import(&world.ctx, "Main", "csv", &text).await?;
        assert_eq!((loaded.added, loaded.skipped), (added, skipped), "{text}");
    }
    Ok(())
}

/// A page: its number, its opening tag and balance, its lines, its closing.
fn page(number: &str, opening: &str, entries: &[String], closing: &str) -> String {
    format!(
        ":20:START\n:25:{IBAN}\n:28C:{number}\n:{opening}\n{}:{closing}\n",
        entries.concat()
    )
}

async fn refused(world: &World, text: &str) -> Result<xlarge_platform::error::AppError> {
    let refused = mt940(world, text).await.expect_err("refused");
    assert_eq!(banking::summary(&world.handle).await?.open, 0, "{text}");
    Ok(refused)
}

/// The guide prints a closing balance its own lines do not come to.
#[tokio::test]
async fn a_statement_that_does_not_add_up_loads_nothing_and_says_by_how_much() -> Result<()> {
    let world = ready().await?;
    let printed = GUIDE.replace("TRY785765,27", "TRY5227,47");
    let err = refused(&world, &printed).await?;
    assert_eq!(err.code, "bank.statement_does_not_add_up");
    let said = |name: &str| err.params.get(name).map(String::as_str);
    assert_eq!(said("statement"), Some("00001/001"));
    assert_eq!(said("opening"), Some("26741.88 TRY"));
    assert_eq!(said("reached"), Some("785765.27 TRY"));
    assert_eq!(said("closing"), Some("5227.47 TRY"));
    assert_eq!(said("difference"), Some("780537.80 TRY"));

    // The second of two statements is the one named, and the first is not
    // taken either.
    let good = page(
        "7/1",
        "60F:C261101TRY100,",
        &[entry("261102", "C50,NTRFNONREF", "A")],
        "62F:C261102TRY150,",
    );
    let lost = page(
        "8/1",
        "60F:C261102TRY150,00",
        &[entry("261103", "C50,00NTRFNONREF", "B")],
        "62F:C261103TRY230,00",
    );
    let err = refused(&world, &format!("{good}{lost}")).await?;
    assert_eq!(err.code, "bank.statement_does_not_add_up");
    assert_eq!(err.params.get("statement").map(String::as_str), Some("8/1"));
    assert_eq!(mt940(&world, &good).await?.added, 1);
    Ok(())
}

#[tokio::test]
async fn a_statement_in_pages_adds_up_page_by_page_through_nought() -> Result<()> {
    let world = ready().await?;
    // From above nought to below it and back, a reversal on each side.
    let one = page(
        "9/1",
        "60F:C261101TRY100,00",
        &[
            entry("261102", "D250,00NTRFNONREF", "A"),
            entry("261102", "RD10,00NTRFNONREF", "B"),
        ],
        "62M:D261102TRY140,00",
    );
    let two = page(
        "9/2",
        "60M:D261102TRY140,00",
        &[
            entry("261102", "C200,00NTRFNONREF", "C"),
            entry("261102", "RC20,00NTRFNONREF", "D"),
        ],
        "62M:C261102TRY40,00",
    );
    let three = page(
        "9/3",
        "60M:C261102TRY40,00",
        &[entry("261102", "D40,00NTRFNONREF", "E")],
        "62F:C261102TRY0,",
    );
    let err = refused(&world, &format!("{one}{three}")).await?;
    assert_eq!(err.code, "bank.statement_page_missing");
    let said = |name: &str| err.params.get(name).map(String::as_str);
    assert_eq!(said("statement"), Some("9/3"));
    assert_eq!(said("difference"), Some("180.00 TRY"));

    let err = refused(
        &world,
        &format!("{one}{}", two.replace("C200,00", "C190,00")),
    )
    .await?;
    assert_eq!(err.code, "bank.statement_does_not_add_up");
    assert_eq!(err.params.get("statement").map(String::as_str), Some("9/2"));

    let whole = mt940(&world, &format!("{one}{two}{three}")).await?;
    assert_eq!((whole.added, whole.skipped), (5, 0));
    Ok(())
}

#[tokio::test]
async fn a_statement_cut_short_or_with_an_unreadable_balance_loads_nothing() -> Result<()> {
    let world = ready().await?;
    let whole = page(
        "7/1",
        "60F:C261101TRY100,00",
        &[entry("261102", "C50,00NTRFNONREF", "A")],
        "62F:C261102TRY150,00",
    );
    let cut = whole.replace(":62F:C261102TRY150,00\n", "");
    let err = refused(&world, &cut).await?;
    assert_eq!(err.code, "bank.statement_cut_short");
    let err = refused(&world, &format!("{cut}{whole}")).await?;
    assert_eq!(err.code, "bank.statement_cut_short");
    let err = refused(&world, &whole.replace("TRY150,00", "150,00")).await?;
    assert_eq!(err.code, "bank.statement_balance");
    // The end mark some banks write after the balance is not part of it.
    assert_eq!(mt940(&world, &format!("{whole}-}}\n")).await?.added, 1);
    Ok(())
}

/// The person who loads a file is told how many of its lines were known.
#[tokio::test]
async fn a_load_says_how_many_lines_were_added_and_how_many_were_known() -> Result<()> {
    let world = ready().await?;
    let monday = entry("261102", "C100,00NTRFNONREF", "A");
    let tuesday = entry("261103", "C100,00NTRFNONREF", "A");
    let load = xlarge_module_bank::actions::definitions()
        .into_iter()
        .find(|action| action.name == "bank.import_statement")
        .expect("the action");
    for (text, added, skipped) in [
        (file(std::slice::from_ref(&monday)), "1", "0"),
        (file(&[monday, tuesday]), "1", "1"),
    ] {
        let input = json!({ "account": "Main", "format": "mt940", "text": text });
        let answer = (load.handler)(world.ctx.clone(), input).await?;
        assert_eq!(
            answer["said"],
            json!({
                "code": "bank.statement_loaded",
                "params": { "added": added, "skipped": skipped },
            })
        );
    }
    for language in ["en", "tr", "de"] {
        let words = xlarge_module_bank::dictionary(language);
        let line = words
            .lines()
            .find(|line| line.starts_with("\"bank.statement_loaded\""))
            .unwrap_or_default();
        assert!(
            line.contains("{added}") && line.contains("{skipped}"),
            "{language}: {line}"
        );
    }
    Ok(())
}

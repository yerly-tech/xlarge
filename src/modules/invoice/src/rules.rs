//! What GIB's business rules ask of the files this product writes.
//!
//! The package's schema (XSD) says which elements stand where, and any XML
//! tool checks it (`just gib-xsd`). Its schematron says the rest, and no tool
//! this product carries runs that. So each rule about a file the product
//! writes is here, under GIB's own rule name and with GIB's own sentence. It
//! is the one list. An invoice and a price note are written and held to it
//! before their number is taken (`needs`), a despatch advice the same way, and
//! edocument's two checks and the tests read it afterwards.
//!
//! Rules about files the product does not write (passenger sales, investment
//! incentive, energy, medicines) are left out. So are the rules about the
//! signature: the integrator adds it. Measured on GIB's packages of
//! 2026-12-23, UBL-TR 1.2.1.

use roxmltree::{Document, Node};
use xlarge_platform::error::{AppError, Result};

/// One rule: the name GIB gives it, GIB's sentence, and the code this product
/// says it with in the reader's language.
#[derive(Debug, PartialEq, Eq)]
pub struct Rule {
    pub name: &'static str,
    pub text: &'static str,
    pub code: &'static str,
}

/// Whose part of the file a rule is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Seller,
    Buyer,
}

/// A rule a file breaks, and about what: a party, a code, a line.
#[derive(Debug)]
pub struct Broken {
    pub rule: &'static Rule,
    pub about: String,
    /// Which party, for a rule about one.
    pub side: Option<Side>,
}

impl Broken {
    /// The refusal a person reads.
    pub fn refusal(&self) -> AppError {
        AppError::new(self.rule.code)
            .with("rule", self.rule.name)
            .with("about", &self.about)
    }
}

/// Every rule, for a reader that wants to know what is checked.
pub mod said {
    use super::Rule;

    // turkish-on-purpose: the sentences are the tax authority's own, quoted so
    // that a refusal here can be found in its package and in an answer of its.
    // An ellipsis stands where the package prints the value it refused.
    pub const VERSION: Rule = Rule {
        name: "UBLVersionIDCheck",
        text: "Geçersiz cbc:UBLVersionID elemanı değeri : '…'. cbc:UBLVersionID değeri '2.1' olmalıdır.",
        code: "edocument.gib.version",
    };
    pub const CUSTOMIZATION: Rule = Rule {
        name: "CustomizationIDCheck",
        text: "Geçersiz cbc:CustomizationID elemanı değeri : '…' cbc:CustomizationID elemanı değeri 'TR1.2' veya 'TR1.2.1' olmalıdır.",
        code: "edocument.gib.customization",
    };
    pub const NUMBER: Rule = Rule {
        name: "InvoiceIDCheck",
        text: "Geçersiz cbc:ID elemanı değeri. cbc:ID elemanı 'ABC2009123456789' formatında olmalıdır.",
        code: "edocument.gib.number",
    };
    pub const COPY: Rule = Rule {
        name: "CopyIndicatorCheck",
        text: "Geçersiz cbc:CopyIndicator elemanı değeri. cbc:CopyIndicator elemanı 'false' değerine eşit olmalıdır.",
        code: "edocument.gib.copy",
    };
    pub const UUID: Rule = Rule {
        name: "UUIDCheck",
        text: "Geçersiz cbc:UUID elemanı değeri. cbc:UUID elemanı UUID formatında olmalıdır.",
        code: "edocument.gib.uuid",
    };
    pub const RETURN_SCENARIO: Rule = Rule {
        name: "InvoiceTypeCodeCheck",
        text: "Fatura tipi IADE iken fatura profili sadece TEMELFATURA , EARSIVFATURA, ILAC_TIBBICIHAZ, YATIRIMTESVIK, IDIS veya KAMU olabilir",
        code: "edocument.gib.return_scenario",
    };
    pub const DAY_AHEAD: Rule = Rule {
        name: "TimeCheck",
        text: "Geçersiz cbc:IssueDate değeri : '…' cbc:IssueDate alanı günün tarihinden ileri bir tarih olamaz",
        code: "edocument.gib.day",
    };
    pub const DAY_OLD: Rule = Rule {
        name: "TimeCheck",
        text: "Geçersiz cbc:IssueDate değeri : '…' cbc:IssueDate alanı 01.01.2005 tarihinden önce bir tarih olamaz",
        code: "edocument.gib.day",
    };
    pub const CURRENCY: Rule = Rule {
        name: "CurrencyCodeCheck",
        text: "Geçersiz cbc:DocumentCurrencyCode elemanı değeri. Geçerli değerler için kod listesine bakınız.",
        code: "edocument.gib.currency",
    };
    pub const COUNTRY: Rule = Rule {
        name: "CountryCodeCheck",
        text: "Geçersiz … elemanı değeri:… Geçerli değerler için kod listesine bakınız.",
        code: "edocument.gib.country",
    };
    pub const CUSTOMS_BUYER: Rule = Rule {
        name: "TaxFreeInvoiceCheck",
        text: "1460415308 vergi Numaralı mükellefe (GÜMRÜK VE TİCARET BAKANLIĞI BİLGİ İŞLEMDAİRESİ BAŞKANLIĞI) yollanan fatura senaryosu 'YOLCUBERABERFATURA' veya IHRACAT olabilir",
        code: "edocument.gib.customs_buyer",
    };
    pub const RATE: Rule = Rule {
        name: "CurrencyCodeCheck",
        text: "Para birimi TRY olmayan belgelerde kur bilgisi zorunludur.",
        code: "edocument.gib.rate",
    };
    pub const RATE_PLACES: Rule = Rule {
        name: "CurrencyCodeCheck",
        text: "Geçersiz cac:PricingExchangeRate/cbc:CalculationRate elemanı değeri. cac:PricingExchangeRate/cbc:CalculationRate elemanı noktadan önce en fazla 15 , noktadan sonra(kuruş) en fazla 6 haneli olmalıdır.",
        code: "edocument.gib.rate_places",
    };
    pub const AMOUNT: Rule = Rule {
        name: "decimalCheck",
        text: "Geçersiz … elemanı değeri. … elemanı noktadan önce en fazla 15 , noktadan sonra(kuruş) en fazla 2 haneli olmalıdır.",
        code: "edocument.gib.amount",
    };
    pub const VKN_LENGTH: Rule = Rule {
        name: "PartyIdentificationTCKNVKNCheck",
        text: "cbc:ID elemanının schemeID niteliği değeri 'VKN' olması durumunda cbc:ID elemanına 10 haneli vergi kimlik numarası yazılmalıdır.",
        code: "edocument.gib.company_number",
    };
    pub const TCKN_LENGTH: Rule = Rule {
        name: "PartyIdentificationTCKNVKNCheck",
        text: "cbc:ID elemanının schemeID niteliği değeri 'TCKN' olması durumunda cbc:ID elemanına 11 haneli TC kimlik numarası yazılmalıdır.",
        code: "edocument.gib.person_number",
    };
    pub const PARTY_SCHEME: Rule = Rule {
        name: "PartyIdentificationSchemeIDCheck",
        text: "Geçersiz schemeID niteliği : '…'. Geçerli değerler için kod listesine bakınız.",
        code: "edocument.gib.party_scheme",
    };
    pub const TAX_NUMBER: Rule = Rule {
        name: "PartyIdentificationPartyNamePersonCheck",
        text: "schemeID niteliği değeri 'VKN' ve ya 'TCKN' olan bir tane cbc:ID elemanı bulunmalıdır.",
        code: "edocument.gib.tax_number",
    };
    pub const TWO_TAX_NUMBERS: Rule = Rule {
        name: "PartyIdentificationPartyNamePersonCheck",
        text: "schemeID niteliği değeri hem 'VKN' hem de 'TCKN' olan cbc:ID elemanları bulunmamalıdır.",
        code: "edocument.gib.two_tax_numbers",
    };
    pub const PARTY_NAME: Rule = Rule {
        name: "PartyIdentificationPartyNamePersonCheck",
        text: "cac:PartyName elemanı geçerli ve boş değer içermeyen cbc:Name elemanı içermelidir.",
        code: "edocument.gib.party_name",
    };
    pub const PERSON: Rule = Rule {
        name: "PartyIdentificationPartyNamePersonCheck",
        text: "cac:Person elemanı geçerli ve boş değer içermeyen cbc:FirstName ve cbc:FamilyName elemanlarına sahip olmalıdır.",
        code: "edocument.gib.person",
    };
    pub const WITHHOLDING_TYPE: Rule = Rule {
        name: "GeneralWithholdingTaxTotalCheck",
        text: "Uyumsuz fatura tipi: '…'. cac:WithholdingTaxTotal elamanı varken fatura tipi TEVKIFAT,YTBTEVKIFAT,IADE,YTBIADE,SGK,SARJ ve SARJANLIK olabilir.",
        code: "edocument.gib.withholding_type",
    };
    pub const WITHHOLDING_CODE: Rule = Rule {
        name: "WithholdingTaxTotalCheck",
        text: "Geçersiz cac:TaxCategory/cac:TaxScheme/cbc:TaxTypeCode elemanı : '…'. Geçerli değerler için kod listesine bakınız.",
        code: "edocument.gib.withholding_code",
    };
    pub const WITHHOLDING_PERCENT: Rule = Rule {
        name: "WithholdingTaxTotalCheck",
        text: "Uyumsuz vergi tipi yüzdesi: '…' vergi tipinin yüzdesi '…' olamaz",
        code: "edocument.gib.withholding_percent",
    };
    pub const EXEMPTION_REASON: Rule = Rule {
        name: "TaxExemptionReasonCheck",
        text: "Vergi miktarı 0 olan 0015 vergi kodlu KDV için cbc:TaxExemptionReason(vergi istisna muhafiyet sebebi) elemanı bulunmalıdır ve boş değer içermemelidir.",
        code: "edocument.gib.exemption_reason",
    };
    pub const EXEMPTION_CODE: Rule = Rule {
        name: "TaxExemptionReasonCodeCheck",
        text: "Geçersiz cbc:TaxExemptionReasonCode niteliği : '…' cbc:TaxExemptionReason(vergi istisna muhafiyet sebebi) elemanı varken cbc:TaxExemptionReasonCode elamanı dolu ve geçerli bir değer olmalıdır. Geçerli değerler için kod listesine bakınız.",
        code: "edocument.gib.exemption_code",
    };
    pub const EXEMPTION_TYPE: Rule = Rule {
        name: "TaxExemptionReasonCodeCheck",
        text: "Uyumsuz fatura tipi: '…'. Vergi istisna muhafiyet kodu : '…' için fatura tipi ISTISNA,IADE,IHRACKAYITLI,SGK,YTBIADE veya YTBISTISNA olabilir.",
        code: "edocument.gib.exemption_type",
    };
    pub const SPECIAL_BASE_TYPE: Rule = Rule {
        name: "TaxExemptionReasonCodeCheck",
        text: "Uyumsuz fatura tipi: '…'. Vergi istisna muhafiyet kodu : '…' için fatura tipi OZELMATRAH,IADE veya SGK olabilir.",
        code: "edocument.gib.exemption_type",
    };
    pub const REGISTERED_EXPORT_TYPE: Rule = Rule {
        name: "TaxExemptionReasonCodeCheck",
        text: "Uyumsuz fatura tipi: '…'. Vergi istisna muhafiyet kodu : '…' için fatura tipi IHRACKAYITLI,IADE veya SGK olabilir.",
        code: "edocument.gib.exemption_type",
    };
    pub const PERMIT_LINE: Rule = Rule {
        name: "TaxExemptionReasonCodeCheck",
        text: "IHRACKAYITLI fatura tipinde 702 Muafiyet sebebi için GTİP ve Alıcı Satır Kodu bilgisi girilmelidir",
        code: "edocument.gib.permit_line",
    };
    pub const PERMIT_SCHEME: Rule = Rule {
        name: "IhracKayitliPartyIdentificationIDTypeCheck",
        text: "Geçersiz Ihraç Kayıtlı schemeID niteliği. Geçerli değerler için kod listesine bakınız.\"",
        code: "edocument.gib.party_scheme",
    };
    pub const NOT_555_HERE: Rule = Rule {
        name: "DemirbasKDVTaxExemptionCheck",
        text: "… senaryolu … fatura tipinde '555' vergi muafiyet kodu kullanılamaz.",
        code: "edocument.gib.exemption_type",
    };
    pub const NO_555_AT_ZERO: Rule = Rule {
        name: "DemirbasKDVTaxExemptionCheck",
        text: "Vergi istisna muafiyet kodu 555 olduğu durumda KDV 0 geçilemez.",
        code: "edocument.gib.exemption_555",
    };
    pub const ORIGINAL: Rule = Rule {
        name: "IADEInvioceCheck",
        text: "0 and count(cac:BillingReference/cac:InvoiceDocumentReference[(cbc:DocumentTypeCode='İADE' or cbc:DocumentTypeCode='IADE') and string-length(normalize-space(cbc:ID)) = 16 ]) = count(cac:BillingReference/cac:InvoiceDocumentReference))\">IADE, TEVKIFATIADE ve YTBIADE fatura tiplerinde iade bilgilerini içeren cbc:DocumentTypeCode değeri IADE ve 16 haneli ID değeri olan iade fatura sayısı kadar cac:BillingReference/cac:InvoiceDocumentReference elemanı içermelidir.",
        code: "edocument.gib.original",
    };
    pub const IBAN: Rule = Rule {
        name: "KamuFaturaCheck",
        text: "inv:Invoice/cbc:ProfileID elemanının değeri 'KAMU' iken cac:PaymentMeans/cac:PayeeFinancialAccount/cbc:ID alanına geçerli bir Türkiye IBAN numarası yazılmalıdır",
        code: "edocument.gib.iban",
    };
    pub const UNIT: Rule = Rule {
        name: "InvoicedQuantityCheck",
        text: "cbc:InvoicedQuantity elemanı geçerli ve boş değer içermeyen bir adet unitCode niteliğine sahip olmalıdır.",
        code: "edocument.gib.unit",
    };
    pub const EXPORT_BUYER: Rule = Rule {
        name: "IhracatYolcuBeraberCheck",
        text: "inv:Invoice elemanı inv:Invoice/cbc:ProfileID elemanının değeri 'IHRACAT' iken, schemeID özelliği PARTYTYPE olan ve değeri EXPORT olan cbc:ID elemanı içeren bir cac:BuyerCustomerParty elemanı içermelidir.",
        code: "edocument.gib.export_buyer",
    };
    pub const EXPORT_TITLE: Rule = Rule {
        name: "OfficelTitleCheck",
        text: "cbc:ProfileID elemanının değeri IHRACAT iken, cac:BuyerCustomerParty/cac:Party/cac:PartyLegalEntity/cbc:RegistrationName elamanı dolu olmalıdır.",
        code: "edocument.gib.export_title",
    };
    pub const EXPORT_TAX_OFFICE: Rule = Rule {
        name: "PartyVDCheck",
        text: "cbc:ProfileID elemanının değeri IHRACAT iken, cac:AccountingSupplierParty/cac:Party/cac:PartyTaxScheme/cac:TaxScheme/cbc:Name elamanı dolu olmalıdır.",
        code: "edocument.gib.export_tax_office",
    };
    pub const INCOTERM: Rule = Rule {
        name: "LineDeliveryCheck",
        text: "cbc:ProfileID elemanının değeri IHRACAT iken, cac:InvoiceLine/cac:Delivery/cac:DeliveryTerms elamanı schemeID niteliği değeri 'INCOTERMS' olan en az bir cbc:ID elemanı içermiyorsa, Invoice/cac:Delivery/cac:DeliveryTerms elamanı schemeID niteliği değeri 'INCOTERMS' olan en az bir cbc:ID elemanı içermelidir.",
        code: "edocument.gib.incoterm",
    };
    pub const EXPORT_ADDRESS: Rule = Rule {
        name: "LineDeliveryCheck",
        text: "cbc:ProfileID elemanının değeri IHRACAT iken Invoice ve cac:InvoiceLine elemanlarından en az bir tanesi cac:Delivery/cac:DeliveryAddress elemanı içermelidir",
        code: "edocument.gib.export_address",
    };
    pub const TRANSPORT_MODE: Rule = Rule {
        name: "LineDeliveryCheck",
        text: "cbc:ProfileID elemanının değeri IHRACAT iken, cac:InvoiceLine elemanı Delivery/cac:Shipment/cac:ShipmentStage/cbc:TransportModeCode elamanı içermiyorsa Invoice elemanı Delivery/cac:Shipment/cac:ShipmentStage/cbc:TransportModeCode elemanı içermelidir",
        code: "edocument.gib.transport_mode",
    };
    pub const CUSTOMS_CODE: Rule = Rule {
        name: "LineDeliveryCheck",
        text: "cbc:ProfileID elemanının değeri IHRACAT iken, cac:InvoiceLine elemanı geçerli ve boş değer içermeyen ccac:Delivery/cac:Shipment/cac:GoodsItem/cbc:RequiredCustomsID elemanı içermelidir.",
        code: "edocument.gib.customs_code",
    };
    pub const INCOTERM_CODE: Rule = Rule {
        name: "DeliveryCodeCheck",
        text: "cbc:ProfileID elemanının değeri IHRACAT iken, schemeID niteliği INCOTERMS olan Geçersiz cac:Delivery/cac:DeliveryTerms/cbc:ID değeri : '…' Geçerli değerler için kod listesine bakınız.",
        code: "edocument.gib.incoterm",
    };
    pub const TRANSPORT_MODE_CODE: Rule = Rule {
        name: "DeliveryCodeCheck",
        text: "Geçersiz cbc:TransportModeCode : '…' Geçerli değerler için kod listesine bakınız.",
        code: "edocument.gib.transport_mode",
    };
    pub const PRINTED_NOTE: Rule = Rule {
        name: "DespatchAdviceTypeCodeCheck",
        text: "DespatchAdviceTypeCode değeri 'MATBUDAN' iken cbc:ID ve cbc:IssueDate alanları dolu olan en az bir tane cac:AdditionalDocumentReference alanı olmalıdır.",
        code: "edocument.gib.printed_note",
    };
    pub const DESPATCH_DAY: Rule = Rule {
        name: "DespatchDateCheck",
        text: "Geçersiz cbc:ActualDespatchDate değeri : '…'. cbc:ActualDespatchDate elamanı YYYY-MM-DD formatında geçerli bir tarih içermelidir.",
        code: "edocument.gib.despatch_day",
    };
    pub const DESPATCH_TIME: Rule = Rule {
        name: "DespatchTimeCheck",
        text: "cbc:ActualDespatchTime elemanı geçerli ve boş olmayan bir değer içermelidir.'…'",
        code: "edocument.gib.despatch_time",
    };
    pub const DESPATCH_DISTRICT: Rule = Rule {
        name: "DespatchAddressCheck",
        text: "DespatchAdvice boş değer içermeyen cac:Shipment/cac:Delivery/cac:DeliveryAddress/cbc:CitySubdivisionName elemanı içermelidir.",
        code: "edocument.gib.despatch_district",
    };
    pub const DESPATCH_CITY: Rule = Rule {
        name: "DespatchAddressCheck",
        text: "DespatchAdvice boş değer içermeyen cac:Shipment/cac:Delivery/cac:DeliveryAddress/cbc:CityName elemanı içermelidir.",
        code: "edocument.gib.despatch_city",
    };
    pub const DESPATCH_COUNTRY: Rule = Rule {
        name: "DespatchAddressCheck",
        text: "DespatchAdvice boş değer içermeyen cac:Shipment/cac:Delivery/cac:DeliveryAddress/cac:Country/cbc:Name elemanı içermelidir.",
        code: "edocument.gib.despatch_country",
    };
    pub const DESPATCH_ZIP: Rule = Rule {
        name: "DespatchAddressCheck",
        text: "Hatalı Posta Kodu :'…' DespatchAdvice boş değer içermeyen geçerli bir cac:Shipment/cac:Delivery/cac:DeliveryAddress/cbc:PostalZone elemanı içermelidir.",
        code: "edocument.gib.despatch_zip",
    };
    pub const CARRIER_OR_DRIVER: Rule = Rule {
        name: "DespatchCarrierDriverCheck",
        text: "DespatchAdvice cac:Shipment/cac:ShipmentStage/cac:DriverPerson veya cac:Shipment/cac:Delivery/cac:CarrierParty alanlarından en az birini içermelidir.",
        code: "edocument.gib.carrier_or_driver",
    };
    pub const DRIVER_FIRST_NAME: Rule = Rule {
        name: "DespatchCarrierDriverCheck",
        text: "cac:Shipment/cac:ShipmentStage/cac:DriverPerson/cbc:FirstName alanı dolu olmalıdır.",
        code: "edocument.gib.driver",
    };
    pub const DRIVER_FAMILY_NAME: Rule = Rule {
        name: "DespatchCarrierDriverCheck",
        text: "cac:Shipment/cac:ShipmentStage/cac:DriverPerson/cbc:FamilyName alanı dolu olmalıdır.",
        code: "edocument.gib.driver",
    };
    pub const DRIVER_NUMBER: Rule = Rule {
        name: "DespatchCarrierDriverCheck",
        text: "cac:Shipment/cac:ShipmentStage/cac:DriverPerson/cbc:NationalityID alanı dolu olmalıdır.",
        code: "edocument.gib.driver",
    };
    pub const PLATE: Rule = Rule {
        name: "LicensePlateIDCheck",
        text: "İrsaliyede şoför bilgisi olduğu durumda plaka bilgisi içeren cac:Shipment/cac:ShipmentStage/cac:TransportMeans/cac:RoadTransport/cbc:LicensePlateID elementi bulunmalıdır.",
        code: "edocument.gib.plate",
    };
    pub const PLATE_SCHEME: Rule = Rule {
        name: "LicensePlateIDSchemeIDCheck",
        text: "Geçersiz cbc:LicensePlateID schemeID niteliği : '…'. Geçerli değerler için kod listesine bakınız.",
        code: "edocument.gib.plate_scheme",
    };
    pub const PLATE_SHAPE: Rule = Rule {
        name: "LicensePlateIDSchemeIDCheck",
        text: "Geçersiz plaka değeri : '…'",
        code: "edocument.gib.plate_shape",
    };
    pub const FOREIGN_PLATE_SHAPE: Rule = Rule {
        name: "LicensePlateIDSchemeIDCheck",
        text: "Geçersiz yabancı plaka değeri : '…'",
        code: "edocument.gib.plate_shape",
    };
    pub const DELIVERED_QUANTITY: Rule = Rule {
        name: "DeliveredQuantityCheck",
        text: "cac:DespatchLine elemanı geçerli ve boş değer içermeyen cbc:DeliveredQuantity elemanı içermelidir.",
        code: "edocument.gib.delivered_quantity",
    };
    pub const DELIVERED_UNIT: Rule = Rule {
        name: "DeliveredQuantityCheck",
        text: "cbc:DeliveredQuantity elemanı dolu ve geçerli değer içeren unitCode niteliğine sahip olmalıdır",
        code: "edocument.gib.unit",
    };
    pub const ITEM_NAME: Rule = Rule {
        name: "ItemNameCheck",
        text: "cac:Item elemanı boş değer içermeyen cbc:Name elemanı içermelidir.",
        code: "edocument.gib.item_name",
    };
    pub const LINE_NUMBER: Rule = Rule {
        name: "DespatchLineIdCheck",
        text: "Geçersiz cbc:ID elemanı değeri. cbc:ID elemanı dolu ve gerçek sayı olmalıdır.",
        code: "edocument.gib.line_number",
    };
}

/// Party schemes the code list has.
const PARTY_SCHEMES: &str = ",TCKN,VKN,HIZMETNO,MUSTERINO,TESISATNO,TELEFONNO,DISTRIBUTORNO\
     ,TICARETSICILNO,TAPDKNO,BAYINO,ABONENO,SAYACNO,EPDKNO,SUBENO,PASAPORTNO\
     ,ARACIKURUMETIKET,ARACIKURUMVKN,CIFTCINO,IMALATCINO,DOSYANO,HASTANO\
     ,MERSISNO,URETICINO,GTB_REFNO,GTB_GCB_TESCILNO,GTB_FIILI_IHRACAT_TARIHI\
     ,ARACKIMLIKNO,PLAKA,SEVKIYATNO,TMCSERINO,";

/// Exemption codes the code list has, but for 308 and 339: those are only on
/// investment-incentive invoices, which this product does not write.
const EXEMPTIONS: &str = ",001,101,102,103,104,105,106,107,108,151,201,202,204,205,206,207,208\
     ,209,211,212,213,214,215,216,217,218,219,220,221,223,225,226,227,228\
     ,229,230,231,232,233,234,235,236,237,238,239,240,241,242,250,301,302\
     ,303,304,305,306,307,309,310,311,312,313,314,315,316,317,318,319,320\
     ,321,322,323,324,325,326,327,328,329,330,331,332,333,334,335,336,337\
     ,338,340,341,342,343,344,350,351,501,555,801,802,803,804,805,806,807\
     ,808,809,810,811,812,701,702,703,704,";

/// The ones titled istisna, which go with these types alone.
const ISTISNA: &str = ",001,101,102,103,104,105,106,107,108,201,202,204,205,206,207,208,209\
     ,211,212,213,214,215,216,217,218,219,220,221,223,225,226,227,228,229\
     ,230,231,232,233,234,235,236,237,238,239,240,241,242,250,301,302,303\
     ,304,305,306,307,308,309,310,311,312,313,314,315,316,317,318,319,320\
     ,321,322,323,324,325,326,327,328,329,330,331,332,333,334,335,336,337\
     ,338,339,340,341,342,343,344,350,501,";
const SPECIAL_BASE: &str = ",801,802,803,804,805,806,807,808,809,810,811,812,";
const REGISTERED_EXPORT: &str = ",701,702,703,704,";

const WITHHOLDINGS: &str = ",601,602,603,604,605,606,607,608,609,610,611,612,613,614,615,616,617\
     ,618,619,620,621,622,623,624,625,626,627,801,802,803,804,805,806,807\
     ,808,809,810,811,812,813,814,815,816,817,818,819,820,821,822,823,824\
     ,825,";

/// A withholding code and its per cent, written together as the list does.
const WITHHOLDING_PERCENTS: &str = ",60130,60140,60290,60350,60370,60450,60550,60690,60790,60890,60950\
     ,60970,61090,61190,61270,61290,61370,61390,61450,61550,61570,61650\
     ,61770,61870,61970,62070,62190,62290,62350,62420,62530,62620,65090\
     ,65050,65070,65020,65030,62740,62750,801100,802100,803100,804100,805100\
     ,806100,807100,808100,809100,810100,811100,812100,813100,814100,815100\
     ,816100,817100,818100,819100,820100,821100,822100,823100,824100,825100,";

/// Currencies and countries the code list has.
const CURRENCIES: &str = ",AED,AFN,ALL,AMD,ANG,AOA,ARS,AUD,AWG,AZN,BAM,BBD,BDT,BGN,BHD,BIF,BMD\
     ,BND,BOB,BOV,BRL,BSD,BTN,BWP,BYN,BZD,CAD,CDF,CHE,CHF,CHW,CLF,CLP,CNY\
     ,COP,COU,CRC,CUC,CUP,CVE,CZK,DJF,DKK,DOP,DZD,EEK,EGP,ERN,ETB,EUR,FJD\
     ,FKP,GBP,GEL,GHS,GIP,GMD,GNF,GTQ,GWP,GYD,HKD,HNL,HRK,HTG,HUF,IDR,ILS\
     ,INR,IQD,IRR,ISK,JMD,JOD,JPY,KES,KGS,KHR,KMF,KPW,KRW,KWD,KYD,KZT,LAK\
     ,LBP,LKR,LRD,LSL,LTL,LVL,LYD,MAD,MDL,MGA,MKD,MMK,MNT,MOP,MRU,MUR,MVR\
     ,MWK,MXN,MXV,MYR,MZN,NAD,NGN,NIO,NOK,NPR,NZD,OMR,PAB,PEN,PGK,PHP,PKR\
     ,PLN,PYG,QAR,RON,RSD,RUB,RWF,SAR,SBD,SCR,SDG,SEK,SGD,SHP,SLE,SLL,SOS\
     ,SRD,SSP,STD,STN,SVC,SYP,SZL,THB,TJS,TMT,TND,TOP,TRY,TTD,TWD,TZS,UAH\
     ,UGX,USD,USN,USS,UYI,UYU,UYW,UZS,VEF,VND,VUV,WST,XAD,XAF,XAG,XAU,XBA\
     ,XBB,XBC,XBD,XCD,XCG,XDR,XFU,XOF,XPD,XPF,XPT,XSU,XTS,XUA,XXX,VED,VES\
     ,YER,ZAR,ZMK,ZMW,ZWG,ZWL,";
const COUNTRIES: &str = ",AF,AX,AL,DZ,AS,AD,AO,AI,AQ,AG,AR,AM,AW,AU,AT,AZ,BS,BH,BD,BB,BY,BE\
     ,BZ,BJ,BM,BT,BO,BA,BW,BV,BR,IO,BN,BG,BF,BI,KH,CM,CA,CV,KY,CF,TD,CL\
     ,CW,CN,CX,CC,CO,KM,CG,CD,CK,CR,CI,HR,CU,CY,CZ,DK,DJ,DM,DO,EC,EG,SV\
     ,GQ,ER,EE,ET,FK,FO,FJ,FI,FR,GF,PF,TF,GA,GM,GE,DE,GH,GI,GR,GL,GD,GP\
     ,GU,GT,GG,GN,GW,GY,HT,HM,VA,HN,HK,HU,IS,IN,ID,IR,IQ,IE,IM,IL,IT,JM\
     ,JP,JE,JO,KZ,KE,KI,KP,KR,KW,KG,LA,LV,LB,LS,LR,LY,LI,LT,LU,MO,MK,MG\
     ,MW,MY,MV,ML,MT,MH,MQ,MR,MU,YT,MX,FM,MD,MC,MN,ME,MS,MA,MZ,MM,NA,NR\
     ,NP,NL,AN,NC,NZ,NI,NE,NG,NU,NF,MP,NO,OM,PK,PW,PS,PA,PG,PY,PE,PH,PN\
     ,PL,PT,PR,QA,RE,RO,RU,RW,BL,SH,KN,LC,MF,PM,VC,WS,SM,ST,SA,SN,RS,SC\
     ,SL,SG,SK,SI,SB,SO,ZA,GS,ES,LK,SD,SR,SJ,SZ,SE,CH,SY,TW,TJ,TZ,TH,TL\
     ,TG,TK,TO,TT,TN,TR,TM,TC,TV,UG,UA,AE,GB,US,UM,UY,UZ,VU,VE,VN,VG,VI\
     ,WF,EH,YE,ZM,ZW,CTR,XK,BQ,SX,ZZ,XZ,SS,";

const DELIVERY_TERMS: &str = ",CFR,CIF,CIP,CPT,DAF,DDP,DDU,DEQ,DES,EXW,FAS,FCA,FOB,DAP,DPU,";

fn listed(list: &str, value: &str) -> bool {
    !value.is_empty() && !value.contains(',') && list.contains(&format!(",{value},"))
}

/// Every element at a path of local names under `node`.
fn at<'a, 'i>(node: Node<'a, 'i>, path: &str) -> Vec<Node<'a, 'i>> {
    path.split('/').fold(vec![node], |found, name| {
        found
            .into_iter()
            .flat_map(|node| {
                node.children()
                    .filter(|child| child.is_element())
                    .filter(|child| child.tag_name().name() == name)
                    .collect::<Vec<_>>()
            })
            .collect()
    })
}

/// The first one's text, its spaces folded; empty when it is not there.
fn text(node: Node<'_, '_>, path: &str) -> String {
    at(node, path)
        .first()
        .and_then(|found| found.text())
        .map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "))
        .unwrap_or_default()
}

fn has(node: Node<'_, '_>, path: &str) -> bool {
    !at(node, path).is_empty()
}

fn digits(text: &str, count: usize) -> bool {
    text.len() == count && text.bytes().all(|byte| byte.is_ascii_digit())
}

/// `^[A-Z0-9]{3}20[0-9]{2}[0-9]{9}$`
fn number_ok(number: &str) -> bool {
    number.is_ascii()
        && number.len() == 16
        && number[..3]
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
        && number[3..].starts_with("20")
        && digits(&number[3..], 13)
}

fn uuid_ok(uuid: &str) -> bool {
    let parts: Vec<&str> = uuid.split('-').collect();
    parts.len() == 5
        && [8, 4, 4, 4, 12].iter().zip(&parts).all(|(len, part)| {
            part.len() == *len && part.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
}

/// A plain amount that is not below zero, with at most `places` decimals.
fn amount_ok(text: &str, places: usize) -> bool {
    let (whole, cents) = text.split_once('.').unwrap_or((text, "0"));
    (1..=17).contains(&whole.len())
        && whole.bytes().all(|byte| byte.is_ascii_digit())
        && (1..=places).contains(&cents.len())
        && cents.bytes().all(|byte| byte.is_ascii_digit())
}

/// `^TR\d{7}[A-Z0-9]{17}$`
fn iban_ok(iban: &str) -> bool {
    iban.is_ascii()
        && iban.len() == 26
        && iban.starts_with("TR")
        && digits(&iban[2..9], 7)
        && iban[9..]
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
}

/// A province's number, 01 to 81.
fn province(text: &str) -> bool {
    digits(text, 2) && (1..=81).contains(&text.parse::<u8>().unwrap_or(0))
}

/// `^(0[1-9]|[1-7][0-9]|8[01])[A-Z]+[0-9]+$`
pub fn plate_ok(plate: &str) -> bool {
    if !plate.is_ascii() || plate.len() < 4 || !province(&plate[..2]) {
        return false;
    }
    let rest = plate[2..].trim_start_matches(|c: char| c.is_ascii_uppercase());
    rest.len() < plate.len() - 2 && !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())
}

pub fn zip_ok(zip: &str) -> bool {
    digits(zip, 5) && province(&zip[..2])
}

/// What is broken so far, and the party being asked about.
#[derive(Default)]
struct Found {
    broken: Vec<Broken>,
    side: Option<Side>,
}

impl Found {
    fn ask(&mut self, holds: bool, rule: &'static Rule, about: &str) {
        if !holds {
            self.broken.push(Broken {
                rule,
                about: about.to_string(),
                side: self.side,
            });
        }
    }

    /// The party at this path, which has to be there.
    fn party(&mut self, root: Node<'_, '_>, path: &str, side: Side) {
        self.side = Some(side);
        let there = at(root, path);
        self.ask(!there.is_empty(), &said::TAX_NUMBER, path);
        for one in there {
            party(self, one);
        }
        self.side = None;
    }
}

/// What a party is called in a refusal: its name, a person's names, or its
/// number.
fn called(party: Node<'_, '_>) -> String {
    let person = format!(
        "{} {}",
        text(party, "Person/FirstName"),
        text(party, "Person/FamilyName")
    );
    [
        text(party, "PartyName/Name"),
        person.trim().to_string(),
        text(party, "PartyIdentification/ID"),
    ]
    .into_iter()
    .find(|name| !name.is_empty())
    .unwrap_or_else(|| "?".into())
}

fn party(found: &mut Found, party: Node<'_, '_>) {
    let who = called(party);
    let numbers = at(party, "PartyIdentification/ID");
    let of = |scheme: &str| {
        numbers
            .iter()
            .filter(|id| id.attribute("schemeID") == Some(scheme))
            .map(|id| id.text().unwrap_or("").trim())
            .collect::<Vec<_>>()
    };
    for id in &numbers {
        let scheme = id.attribute("schemeID").unwrap_or("");
        found.ask(listed(PARTY_SCHEMES, scheme), &said::PARTY_SCHEME, scheme);
    }
    let (companies, people) = (of("VKN"), of("TCKN"));
    found.ask(
        companies.len() == 1 || people.len() == 1,
        &said::TAX_NUMBER,
        &who,
    );
    found.ask(
        !(companies.len() == 1 && people.len() == 1),
        &said::TWO_TAX_NUMBERS,
        &who,
    );
    for number in &companies {
        found.ask(number.len() == 10, &said::VKN_LENGTH, &who);
        found.ask(
            !text(party, "PartyName/Name").is_empty(),
            &said::PARTY_NAME,
            number,
        );
    }
    for number in &people {
        found.ask(number.len() == 11, &said::TCKN_LENGTH, &who);
        found.ask(
            !text(party, "Person/FirstName").is_empty()
                && !text(party, "Person/FamilyName").is_empty(),
            &said::PERSON,
            &who,
        );
    }
}

fn head(found: &mut Found, root: Node<'_, '_>) {
    let customization = text(root, "CustomizationID");
    found.ask(
        matches!(customization.as_str(), "TR1.2" | "TR1.2.1"),
        &said::CUSTOMIZATION,
        &customization,
    );
    let number = text(root, "ID");
    found.ask(number_ok(&number), &said::NUMBER, &number);
    let uuid = text(root, "UUID");
    found.ask(uuid_ok(&uuid), &said::UUID, &uuid);
    for country in root
        .descendants()
        .filter(|node| node.tag_name().name() == "IdentificationCode")
    {
        let code = country.text().unwrap_or("").trim();
        found.ask(listed(COUNTRIES, code), &said::COUNTRY, code);
    }
}

/// Every `IssueDate` in the file, the document's own and that of one it names:
/// from 2005 on, and not after `today`, the day the file is asked about.
fn days(found: &mut Found, root: Node<'_, '_>, today: Option<chrono::NaiveDate>) {
    let first = chrono::NaiveDate::from_ymd_opt(2005, 1, 1);
    for node in root
        .descendants()
        .filter(|node| node.tag_name().name() == "IssueDate")
    {
        let day = node.text().unwrap_or("").trim();
        let on = chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").ok();
        found.ask(on.is_some() && on >= first, &said::DAY_OLD, day);
        found.ask(
            on.zip(today).is_none_or(|(on, today)| on <= today),
            &said::DAY_AHEAD,
            day,
        );
    }
}

fn withholding(found: &mut Found, node: Node<'_, '_>) {
    for part in at(node, "WithholdingTaxTotal/TaxSubtotal") {
        let code = text(part, "TaxCategory/TaxScheme/TaxTypeCode");
        let percent = text(part, "Percent");
        found.ask(listed(WITHHOLDINGS, &code), &said::WITHHOLDING_CODE, &code);
        found.ask(
            listed(WITHHOLDING_PERCENTS, &format!("{code}{percent}")),
            &said::WITHHOLDING_PERCENT,
            &format!("{code}, {percent}"),
        );
    }
}

fn zero(text: &str) -> bool {
    text.parse::<rust_decimal::Decimal>()
        .is_ok_and(|value| value.is_zero())
}

fn taxes(found: &mut Found, root: Node<'_, '_>, scenario: &str, kind: &str) {
    let back = kind == "IADE";
    for part in at(root, "TaxTotal/TaxSubtotal") {
        let code = text(part, "TaxCategory/TaxExemptionReasonCode");
        let reason = text(part, "TaxCategory/TaxExemptionReason");
        let vat = text(part, "TaxCategory/TaxScheme/TaxTypeCode") == "0015";
        found.ask(
            back || matches!(kind, "IHRACKAYITLI" | "OZELMATRAH" | "SGK")
                || !vat
                || !zero(&text(part, "TaxAmount"))
                || !reason.is_empty(),
            &said::EXEMPTION_REASON,
            &code,
        );
        found.ask(
            !has(part, "TaxCategory/TaxExemptionReason") || listed(EXEMPTIONS, &code),
            &said::EXEMPTION_CODE,
            &code,
        );
        found.ask(
            !listed(ISTISNA, &code) || back || matches!(kind, "ISTISNA" | "IHRACKAYITLI" | "SGK"),
            &said::EXEMPTION_TYPE,
            &code,
        );
        found.ask(
            !listed(SPECIAL_BASE, &code) || back || matches!(kind, "OZELMATRAH" | "SGK"),
            &said::SPECIAL_BASE_TYPE,
            &code,
        );
        found.ask(
            !listed(REGISTERED_EXPORT, &code) || back || matches!(kind, "IHRACKAYITLI" | "SGK"),
            &said::REGISTERED_EXPORT_TYPE,
            &code,
        );
    }
    let fixed_asset = at(
        root,
        "TaxTotal/TaxSubtotal/TaxCategory/TaxExemptionReasonCode",
    )
    .iter()
    .any(|code| code.text().map(str::trim) == Some("555"));
    if fixed_asset {
        found.ask(
            matches!(scenario, "TEMELFATURA" | "TICARIFATURA" | "EARSIVFATURA")
                && !matches!(kind, "ISTISNA" | "IHRACKAYITLI"),
            &said::NOT_555_HERE,
            "555",
        );
        let free = at(root, "TaxTotal/TaxSubtotal")
            .into_iter()
            .chain(at(root, "InvoiceLine/TaxTotal/TaxSubtotal"))
            .any(|part| zero(&text(part, "Percent")) || zero(&text(part, "TaxAmount")));
        found.ask(!free, &said::NO_555_AT_ZERO, "555");
    }
}

/// Goods sold under the buyer's inward processing permit (702): every line has
/// its customs code and the buyer's line on that permit, twelve characters and
/// eleven.
fn permit(found: &mut Found, root: Node<'_, '_>, kind: &str) {
    const ISSUER: &str =
        "TransportHandlingUnit/CustomsDeclaration/IssuerParty/PartyIdentification/ID";
    let used = at(
        root,
        "TaxTotal/TaxSubtotal/TaxCategory/TaxExemptionReasonCode",
    )
    .iter()
    .any(|code| code.text().map(str::trim) == Some("702"));
    if kind != "IHRACKAYITLI" || !used {
        return;
    }
    let long = |id: &Node<'_, '_>, count: usize| {
        id.text()
            .is_some_and(|text| text.trim().chars().count() == count)
    };
    for line in at(root, "InvoiceLine") {
        let named = at(line, "Delivery/Shipment").into_iter().any(|shipment| {
            at(shipment, "GoodsItem/RequiredCustomsID")
                .iter()
                .any(|id| long(id, 12))
                && at(shipment, ISSUER)
                    .iter()
                    .any(|id| id.attribute("schemeID") == Some("ALICIDIBSATIRKOD") && long(id, 11))
        });
        found.ask(named, &said::PERMIT_LINE, &text(line, "Item/Name"));
        for id in at(line, &format!("Delivery/Shipment/{ISSUER}")) {
            let scheme = id.attribute("schemeID").unwrap_or("");
            found.ask(
                matches!(scheme, "" | "SATICIDIBSATIRKOD" | "ALICIDIBSATIRKOD"),
                &said::PERMIT_SCHEME,
                scheme,
            );
        }
    }
}

fn export(found: &mut Found, root: Node<'_, '_>) {
    let buyer = at(root, "BuyerCustomerParty/Party");
    let marked = buyer.iter().any(|party| {
        at(*party, "PartyIdentification/ID").iter().any(|id| {
            id.attribute("schemeID") == Some("PARTYTYPE")
                && id.text().map(str::trim) == Some("EXPORT")
        })
    });
    found.ask(marked, &said::EXPORT_BUYER, "");
    let who = buyer
        .first()
        .map_or_else(String::new, |party| called(*party));
    found.ask(
        !text(
            root,
            "BuyerCustomerParty/Party/PartyLegalEntity/RegistrationName",
        )
        .is_empty(),
        &said::EXPORT_TITLE,
        &who,
    );
    let seller = at(root, "AccountingSupplierParty/Party");
    found.ask(
        !text(
            root,
            "AccountingSupplierParty/Party/PartyTaxScheme/TaxScheme/Name",
        )
        .is_empty(),
        &said::EXPORT_TAX_OFFICE,
        &seller
            .first()
            .map_or_else(String::new, |party| called(*party)),
    );
    for line in at(root, "InvoiceLine") {
        let name = text(line, "Item/Name");
        let said_once = |path: &str| has(line, path) || has(root, path);
        found.ask(
            said_once("Delivery/DeliveryTerms/ID"),
            &said::INCOTERM,
            &name,
        );
        found.ask(
            said_once("Delivery/DeliveryAddress"),
            &said::EXPORT_ADDRESS,
            &name,
        );
        found.ask(
            said_once("Delivery/Shipment/ShipmentStage/TransportModeCode"),
            &said::TRANSPORT_MODE,
            &name,
        );
        found.ask(
            !text(line, "Delivery/Shipment/GoodsItem/RequiredCustomsID").is_empty(),
            &said::CUSTOMS_CODE,
            &name,
        );
    }
}

fn delivery_codes(found: &mut Found, root: Node<'_, '_>) {
    let mut places = at(root, "Delivery");
    places.extend(at(root, "InvoiceLine/Delivery"));
    for place in places {
        for term in at(place, "DeliveryTerms/ID") {
            let code = term.text().unwrap_or("").trim();
            found.ask(
                term.attribute("schemeID") == Some("INCOTERMS") && listed(DELIVERY_TERMS, code),
                &said::INCOTERM_CODE,
                code,
            );
        }
        for mode in at(place, "Shipment/ShipmentStage/TransportModeCode") {
            let code = mode.text().unwrap_or("").trim();
            found.ask(digits(code, 1), &said::TRANSPORT_MODE_CODE, code);
        }
    }
}

fn invoice(root: Node<'_, '_>) -> Found {
    let mut found = Found::default();
    let version = text(root, "UBLVersionID");
    found.ask(version == "2.1", &said::VERSION, &version);
    head(&mut found, root);
    let scenario = text(root, "ProfileID");
    let kind = text(root, "InvoiceTypeCode");
    found.ask(text(root, "CopyIndicator") == "false", &said::COPY, "");
    found.ask(
        kind != "IADE" || matches!(scenario.as_str(), "TEMELFATURA" | "EARSIVFATURA" | "KAMU"),
        &said::RETURN_SCENARIO,
        &scenario,
    );
    let currency = text(root, "DocumentCurrencyCode");
    found.ask(listed(CURRENCIES, &currency), &said::CURRENCY, &currency);
    if currency != "TRY" {
        let rate = text(root, "PricingExchangeRate/CalculationRate");
        found.ask(!rate.is_empty(), &said::RATE, &currency);
        found.ask(
            rate.is_empty() || amount_ok(&rate, 6),
            &said::RATE_PLACES,
            &rate,
        );
    }
    if matches!(kind.as_str(), "IADE" | "TEVKIFATIADE") {
        let originals = at(root, "BillingReference/InvoiceDocumentReference");
        let named = !originals.is_empty()
            && originals.iter().all(|one| {
                text(*one, "DocumentTypeCode") == "IADE" && text(*one, "ID").chars().count() == 16
            });
        found.ask(
            named,
            &said::ORIGINAL,
            &text(root, "BillingReference/InvoiceDocumentReference/ID"),
        );
    }
    found.party(root, "AccountingSupplierParty/Party", Side::Seller);
    found.party(root, "AccountingCustomerParty/Party", Side::Buyer);
    let customs = at(root, "AccountingCustomerParty/Party/PartyIdentification/ID")
        .iter()
        .any(|id| id.text().map(str::trim) == Some("1460415308"));
    found.ask(
        !customs || matches!(scenario.as_str(), "IHRACAT" | "KAMU"),
        &said::CUSTOMS_BUYER,
        "1460415308",
    );
    if scenario == "KAMU" {
        let iban = text(root, "PaymentMeans/PayeeFinancialAccount/ID");
        found.ask(iban_ok(&iban), &said::IBAN, &iban);
    }
    taxes(&mut found, root, &scenario, &kind);
    permit(&mut found, root, &kind);
    let withheld = has(root, "WithholdingTaxTotal");
    found.ask(
        !withheld || matches!(kind.as_str(), "TEVKIFAT" | "IADE" | "SGK"),
        &said::WITHHOLDING_TYPE,
        &kind,
    );
    withholding(&mut found, root);
    for path in [
        "TaxTotal/TaxAmount",
        "LegalMonetaryTotal/LineExtensionAmount",
        "LegalMonetaryTotal/TaxExclusiveAmount",
        "LegalMonetaryTotal/TaxInclusiveAmount",
        "LegalMonetaryTotal/AllowanceTotalAmount",
        "LegalMonetaryTotal/PayableAmount",
    ] {
        for value in at(root, path) {
            let value = value.text().unwrap_or("").trim();
            found.ask(amount_ok(value, 2), &said::AMOUNT, value);
        }
    }
    if scenario == "IHRACAT" {
        export(&mut found, root);
    }
    delivery_codes(&mut found, root);
    for line in at(root, "InvoiceLine") {
        withholding(&mut found, line);
        for quantity in at(line, "InvoicedQuantity") {
            found.ask(
                quantity
                    .attribute("unitCode")
                    .is_some_and(|unit| !unit.trim().is_empty()),
                &said::UNIT,
                &text(line, "Item/Name"),
            );
        }
    }
    found
}

fn day_ok(day: &str) -> bool {
    chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").is_ok()
}

fn despatch(root: Node<'_, '_>) -> Found {
    let mut found = Found::default();
    head(&mut found, root);
    if text(root, "DespatchAdviceTypeCode") == "MATBUDAN" {
        let named = at(root, "AdditionalDocumentReference")
            .iter()
            .any(|one| !text(*one, "ID").is_empty() && !text(*one, "IssueDate").is_empty());
        found.ask(named, &said::PRINTED_NOTE, "");
    }
    found.party(root, "DespatchSupplierParty/Party", Side::Seller);
    found.party(root, "DeliveryCustomerParty/Party", Side::Buyer);
    let day = text(root, "Shipment/Delivery/Despatch/ActualDespatchDate");
    found.ask(day_ok(&day), &said::DESPATCH_DAY, &day);
    found.ask(
        !text(root, "Shipment/Delivery/Despatch/ActualDespatchTime").is_empty(),
        &said::DESPATCH_TIME,
        "",
    );
    let who = at(root, "DeliveryCustomerParty/Party")
        .first()
        .map_or_else(String::new, |party| called(*party));
    for (path, rule) in [
        ("CitySubdivisionName", &said::DESPATCH_DISTRICT),
        ("CityName", &said::DESPATCH_CITY),
        ("Country/Name", &said::DESPATCH_COUNTRY),
    ] {
        let value = text(root, &format!("Shipment/Delivery/DeliveryAddress/{path}"));
        found.ask(!value.is_empty(), rule, &who);
    }
    found.ask(
        zip_ok(&text(root, "Shipment/Delivery/DeliveryAddress/PostalZone")),
        &said::DESPATCH_ZIP,
        &who,
    );
    let drivers = at(root, "Shipment/ShipmentStage/DriverPerson");
    let carriers = at(root, "Shipment/Delivery/CarrierParty");
    found.ask(
        !drivers.is_empty() || !carriers.is_empty(),
        &said::CARRIER_OR_DRIVER,
        &who,
    );
    for carrier in carriers {
        for id in at(carrier, "PartyIdentification/ID") {
            let scheme = id.attribute("schemeID").unwrap_or("");
            let number = id.text().unwrap_or("").trim();
            found.ask(listed(PARTY_SCHEMES, scheme), &said::PARTY_SCHEME, scheme);
            found.ask(
                scheme != "VKN" || number.len() == 10,
                &said::VKN_LENGTH,
                &called(carrier),
            );
            found.ask(
                scheme != "TCKN" || number.len() == 11,
                &said::TCKN_LENGTH,
                &called(carrier),
            );
        }
    }
    if let Some(driver) = drivers.first() {
        for (path, rule) in [
            ("FirstName", &said::DRIVER_FIRST_NAME),
            ("FamilyName", &said::DRIVER_FAMILY_NAME),
            ("NationalityID", &said::DRIVER_NUMBER),
        ] {
            found.ask(!text(*driver, path).is_empty(), rule, "");
        }
    }
    let plates = at(
        root,
        "Shipment/ShipmentStage/TransportMeans/RoadTransport/LicensePlateID",
    );
    found.ask(drivers.is_empty() || !plates.is_empty(), &said::PLATE, "");
    for plate in plates {
        let value = plate.text().unwrap_or("").trim();
        match plate.attribute("schemeID") {
            Some("PLAKA") => found.ask(plate_ok(value), &said::PLATE_SHAPE, value),
            Some("YABANCIPLAKA") => found.ask(
                !value.is_empty()
                    && value.bytes().all(|byte| {
                        byte.is_ascii_uppercase()
                            || byte.is_ascii_digit()
                            || matches!(byte, b'-' | b'_')
                    }),
                &said::FOREIGN_PLATE_SHAPE,
                value,
            ),
            other => found.ask(false, &said::PLATE_SCHEME, other.unwrap_or("")),
        }
    }
    for line in at(root, "DespatchLine") {
        let name = text(line, "Item/Name");
        let id = text(line, "ID");
        found.ask(!name.is_empty(), &said::ITEM_NAME, &id);
        found.ask(
            id.parse::<rust_decimal::Decimal>().is_ok(),
            &said::LINE_NUMBER,
            &id,
        );
        found.ask(
            !text(line, "DeliveredQuantity").is_empty(),
            &said::DELIVERED_QUANTITY,
            &name,
        );
        found.ask(
            at(line, "DeliveredQuantity").iter().all(|quantity| {
                quantity
                    .attribute("unitCode")
                    .is_some_and(|unit| !unit.trim().is_empty())
            }),
            &said::DELIVERED_UNIT,
            &name,
        );
    }
    found
}

/// Every rule an invoice or a despatch advice breaks, in the order asked, but
/// for the one that needs to know what day it is. Text that is not one of the
/// two is `edocument.bad_file`.
pub fn broken(xml: &str) -> Result<Vec<Broken>> {
    read(xml, None)
}

/// The same with that one: a file dated after `today` is refused.
pub fn broken_on(xml: &str, today: chrono::NaiveDate) -> Result<Vec<Broken>> {
    read(xml, Some(today))
}

fn read(xml: &str, today: Option<chrono::NaiveDate>) -> Result<Vec<Broken>> {
    let document = Document::parse(xml).map_err(|_| AppError::new("edocument.bad_file"))?;
    let root = document.root_element();
    let mut found = match root.tag_name().name() {
        "Invoice" => invoice(root),
        "DespatchAdvice" => despatch(root),
        _ => return Err(AppError::new("edocument.bad_file")),
    };
    days(&mut found, root, today);
    Ok(found.broken)
}

/// Refuse a file at the first rule it breaks, naming what is missing.
pub fn keeps(xml: &str) -> Result<()> {
    first(&broken(xml)?)
}

/// The same on a day: a file dated after `today` is refused as well.
pub fn keeps_on(xml: &str, today: chrono::NaiveDate) -> Result<()> {
    first(&broken_on(xml, today)?)
}

fn first(broken: &[Broken]) -> Result<()> {
    match broken.first() {
        Some(first) => Err(first.refusal()),
        None => Ok(()),
    }
}

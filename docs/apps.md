# Apps

What a buyer understands (spec 145), generated from `src/catalog`. The core is free and is never an app. What an app costs is the price list in the database (spec 146), which this page does not copy.

**Core:** `partners`, `products`, `uom`, `tax`, `currency`, `documents`, `employees`, `departments`, `country`, `platform`.

An app marked commercial is one of the commercial offerings (spec 207, amendment 1): a vertical's, or a contracted adapter of `xlarge-cloud`. It is paid and runs only in the hosted service; the one exception is the self-hosted e-document add-on (spec 184). Its catalog edition is `enterprise`. A community app is in this repository, free to self-host.

A module marked beta is new and still has open findings: its name wears a Beta mark and its first screen says to check the figures before relying on them. The mark comes from the module's manifest.

## Operations (`operasyon`)

### Sales

Satış · Sales · Verkauf

Quotes, orders and subscriptions: what was offered to a customer and what they accepted.

Modules: `sales`. Edition: community.

### Purchasing

Satın Alma · Purchasing · Einkauf

Material requests, orders to suppliers, receipts and the supplier's invoice.

Modules: `purchase`. Edition: community. Needs: `stock`, `invoice`.

### Stock

Stok · Stock · Lager

What is where: places, batches, moves, stocktakes and what the stock is worth.

Modules: `stock`. Edition: community. Needs: `sales`.

### Point of sale

Hızlı Satış · Point of sale · Kasse

A sale at the counter in one step: the goods leave the till's shelf and the payment is taken.

Modules: `pos`, `loyalty`. Edition: community. Needs: `sales`, `stock`.

### Quality

Kalite · Quality · Qualität

Daily quality: checks, nonconformities, complaints and the checklists people run.

Modules: `quality`. Edition: community.

### Electronic signatures

Elektronik İmza · Electronic signatures · Elektronische Signatur

The workspace's signing key, and the signatures on its documents.

Modules: `esign`. Edition: community.

### Procedures

Prosedürler · Procedures · Verfahren

Versioned procedures, the runs people make of them, and a second person's approval.

Modules: `procedures`. Edition: community.

### Statistics

İstatistik · Statistics · Statistik

Gauge studies, process capability and experiments, read from the data.

Modules: `stats`. Edition: community.

### Quality management

Kalite Yönetimi · Quality management · Qualitätsmanagement

Corrective actions, internal audits, risks and management reviews.

Modules: `qms`. Edition: community. Needs: `quality`, `esign`.

### Recall

Geri Çağırma · Recall · Rückruf

A recall freezes the results and certificates a lot touched, and tells each customer once.

Modules: `recall`. Edition: community. Needs: `stock`, `purchase`, `manufacturing`, `sales`.

### Vehicles

Araçlar · Vehicles · Fuhrpark

The fleet: a vehicle, its driver, and the log of fuel, maintenance and inspections.

Modules: `vehicles`. Edition: community.

### Visitors

Ziyaretçiler · Visitors · Besucher

Reception's visitors: who is expected, who is in the building and who has left.

Modules: `visitors`. Edition: community.

### Weighbridge

Kantar · Weighbridge · Fahrzeugwaage

Weighbridge tickets: a vehicle's two weights and the net.

Modules: `weighbridge`. Edition: community.

### Emergencies

Acil Durum · Emergencies · Notfall

Emergency plans, the drills that were held and the crisis centre while it is live.

Modules: `emergency`. Edition: community.

## Manufacturing (`uretim`)

### Manufacturing

Üretim · Manufacturing · Fertigung

Bills of materials, the orders that make goods, and work sent to a subcontractor.

Modules: `manufacturing`, `subcontracting`. Edition: community. Needs: `stock`, `purchase`.

### Instruments and calibration

Cihaz ve Kalibrasyon · Instruments and calibration · Geräte und Kalibrierung

Instruments and fixed assets, the maintenance on them, and whether calibration is current.

Modules: `equipment`, `calibration`, `assets`. Edition: community.

## Laboratory (`laboratuvar`)

### Laboratory

Laboratory work is the private `xlarge-lims` vertical. It runs only in the company's hosted service (spec 207, decision 1). Its source is not in this repository, and its apps are not listed here.

### Customer portal

Müşteri Portalı · Customer portal · Kundenportal

The link a customer opens to see their own samples and reports.

Modules: `customer_portal`. Edition: community. Needs: `sales`, `stock`, `invoice`, `project`.

## Finance (`finans`)

### Invoicing

Fatura · Invoicing · Rechnung

Sales invoices, their numbers, the e-invoice file and the payments against them.

Modules: `invoice`. Edition: community. Needs: `sales`.

### E-invoice sending

E-fatura gönderimi · E-invoice sending · E-Rechnungsversand

Sends an issued invoice to the tax authority and shows what the authority did with it.

Modules: `einvoice`. Edition: commercial. Needs: `invoice`.

### E-documents

E-belge · E-documents · E-Dokumente

Checks the e-invoice file, keeps an incoming draft, and shows the invoice and delivery PDFs. Sending stays with the paid connection.

Modules: `edocument`. Edition: community. Needs: `purchase`.

### Accounting

Muhasebe · Accounting · Buchhaltung

The books and the bank: the chart, the journal, the statements, and cheques matched to invoices.

Modules: `accounting`, `bank`. Edition: community. Needs: `invoice`.

### Import from another ERP

Başka bir ERP'den içe aktarma · Import from another ERP · Import aus einem anderen ERP

Partners, products, the chart and open customer invoices, brought across from a CSV, XLS or XLSX export, field names or a recorded JSON-RPC reply.

Modules: `erp_import`. Edition: community. Needs: `accounting`, `invoice`.

### Expenses

Masraf · Expenses · Spesen

What a person paid for the business, submitted, approved and paid back.

Modules: `expense`. Edition: community. Needs: `sales`, `invoice`.

### Payment

Ödeme · Payment · Zahlung

A workspace's own way to take a payment on a quote or an invoice: a trial demo, a bank transfer, or iyzico. The card stays on the provider's page.

Modules: `payment`. Edition: community. Needs: `accounting`, `invoice`, `sales`.

## Relations (`iliski`)

### CRM

CRM · CRM · CRM

Leads before the quote, their activities, and one e-mail sent to many who consented.

Modules: `crm`, `campaigns`. Edition: community.

### Dealers

Bayiler · Dealers · Händler

A partner who sells your products: their price tier and the orders they place.

Modules: `dealers`. Edition: community. Needs: `sales`.

## People (`insan`)

### Human resources

İnsan Kaynakları · Human resources · Personal

The personnel card, attendance, payroll, recruitment, training, objectives, teams and the suggestion box.

Modules: `personnel`, `attendance`, `payroll` (beta), `recruitment`, `trainings`, `okr`, `feedback`, `teams`. Edition: community.

### Occupational health and safety

İş Sağlığı ve Güvenliği · Occupational health and safety · Arbeitsschutz

Incidents and near misses, their causes, and the actions opened from them.

Modules: `ohs`. Edition: community.

### Meetings and events

Toplantı ve Etkinlik · Meetings and events · Besprechungen und Veranstaltungen

Meetings with their agenda and minutes, and the company's events on the same month.

Modules: `meetings`, `company_events`. Edition: community.

### Content and announcements

Belgeler ve İçerik · Content and announcements · Inhalte und Ankündigungen

Ready texts a record can use, and announcements on the board.

Modules: `content_templates`, `communication`. Edition: community.

### Workplace

İşyeri · Workplace · Arbeitsplatz

The cafeteria's menu, catering and cleaning on a schedule.

Modules: `workplace`, `lunch`. Edition: community.

## Services (`hizmet`)

### Projects

Proje · Projects · Projekte

A customer's project: the task board, the hours logged and the hours not yet billed.

Modules: `project`. Edition: community.

### Field service

Servis · Field service · Service

Jobs at a customer's site, repairs at the bench and the work orders given inside.

Modules: `service`, `repair`, `work_orders`. Edition: community. Needs: `stock`.

### Inspection

Muayene · Inspection · Prüfung

Plan an inspection, give it to an authorised inspector, and keep the copied checklist, the photo and the frozen report.

Modules: `inspection`. Edition: community.

### Helpdesk

Destek · Helpdesk · Support

A customer's tickets, who they were given to and when they closed.

Modules: `helpdesk`. Edition: community.

### Appointments

Randevu · Appointments · Termine

The kinds of appointment on offer, the open hours and what was booked.

Modules: `appointment`. Edition: community.

### Website

Web sitesi · Website · Webseite

The public site: its pages, its menu, its redirects and the address a visitor opens.

Modules: `website`, `livechat`. Edition: community.

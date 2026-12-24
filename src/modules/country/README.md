# Country

A country is a data package a workspace chooses when it opens (spec 186). Community holds the packages. `tr` is the only one this build loads: the uniform chart, the VAT rates and the export fiscal position, by calling the seeds that already exist, and the istisna codes and tevkifat fractions from GİB UBL-TR Kod Listeleri V1.43 (file date 2026-07-27, in force 2026-09-14), with 555 from the list beside the exemptions. Once chosen, an invoice or fiscal-position exemption must be on that compiled list. A workspace cannot upload a package of its own.

`de` is a package id and nothing else. Germany (SKR03, SKR04, USt, XRechnung) is refused until somebody asks. No German account, rate or XML name is stored here.

KDV-1, Ba-Bs and e-Defter are not this package. They are the module `filing`, which is not built yet; by spec 207 amendment 1 it comes to the core when it is. See `src/enterprise/README.md`.

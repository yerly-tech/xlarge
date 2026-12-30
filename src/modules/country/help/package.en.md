+++
id = "country.about"
module = "country"
lang = "en"
title = "Choosing a country package"
screens = ["country.package"]
asks = ["which country does this workspace use", "load the Turkish chart of accounts"]
+++
A country package loads the chart of accounts, tax rates and export position. Only the Turkish package is available.

## How to do it
1. In the menu, under **System**, open **Country**.
2. The screen shows the package the workspace chose, or nothing if it has not chosen.
3. The owner or a manager enters **tr** and clicks **Choose country**.

Choosing **tr** again adds only an account, a rate, an exemption code or a withholding code the package gained since. It does not rename an account the workspace already has. The exemption codes and the withholding fractions are GİB's UBL-TR code list V1.43, dated 2026-07-27.

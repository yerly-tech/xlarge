+++
id = "website.about"
module = "website"
lang = "en"
title = "What the website is for"
screens = ["website.list"]
asks = ["what is the website for", "how do I publish a page"]
+++
The website is the pages a stranger can read, on the workspace's site address. A page has an address, a title and a published switch. Until it is published, it is not on the site, the sitemap or robots.txt. Putting a page away archives it; it is not deleted.

A member's public profile is at /members and their id. It shows their name, picture, the day they joined, their karma points and their badges. It is on the site only when that member turns it on.

The block editor is a form. Each block moves up or down or is removed. A pointer can drag a block to a new place, or drag a kind from the palette into the page. The up and down buttons and the kind list do the same. A new block is one of the kinds the site already draws. The preview is that same page. Saving writes the blocks the page is drawn from. A drop does not save.

A form block is the contact form. It asks a small sum this server checks. The page loads no outside script.

The shop lists a published product with its pictures and its web category. A draft stays off the list and off its page. The product page also shows the product's website description, its picture gallery, and its alternative and accessory products. An empty gallery shows nothing. The list filters by attribute value: `/shop?a=<value>` keeps a product when one live variant carries every named value. A product with only its default variant stays on the list until a value is named.

A published delivery method is on the product page, with its fee rules by weight, by amount or as a flat fee, in whole numbers of the currency's smallest unit (kuruş, yen, fils). Nothing is ordered from that page.

The cart is at /shop/cart. A visitor keeps one cart in a cookie and needs no account. A signed-in customer keeps their own, and signing in joins the visitor's cart into it. The customer names a delivery address and a delivery method. The fee is one rule: an amount band when the goods reach it, otherwise a weight band, otherwise the flat fee. Before paying, the customer ticks two boxes. One links to the distance sales contract and one links to the preliminary information form, both published pages of this site. The order is written once, when the payment is done or a bank transfer is chosen. A cart left for the workspace's wait (four hours unless that setting is changed), by someone who gave an e-mail and asked for offers, gets one reminder.

A delivery method can name pickup points: a place, a city and an address. A published point of a published method is on the product page. Choosing one names the order it is collected on. That order shows the place. Nothing is paid from the page.

A signed-in portal customer can save a published product on a wishlist. The list is theirs alone. A stranger and a staff session are not shown it. A customer may ask to be told when a kept product is back in stock, and gets one mail when it is.

A published listing that has a price is in the product feed, as XML and as CSV. The product page does not show that price.

A published forum lists questions. A portal customer asks, answers, votes once and accepts one answer. A hidden question or answer is not on the page. A question carries up to five tags and the board filters by one. Karma counts accepted answers and votes; a customer reads their own.

A published job posting is on the jobs page. A visitor applies with a name and may add an email, a phone number, a note and a CV. The CV is a PDF or DOCX of at most 2 MB and is kept with the applicant. That application becomes an applicant on the opening the posting names. A draft stays off the page.

A listed dealer has a page: its name, its city and its level. The list filters by city and has no map. A dealer that is not listed is not on it. The page shows no price.

A mail template is a list of the same blocks as a page. The preview is mail-safe HTML: no script and no form. Saving keeps the template. Nothing is sent from it.

A subscribe block asks for an e-mail. The address stays pending until the person posts the confirm link from the mail. That mail also carries a link to stop. The row keeps the source and, once confirmed, the time. Nothing is paid.

A published product and a published post each have a shareable card, an SVG picture of the name. It shows no price. A draft has none.

The blog lists published posts, with a date, tags, an RSS feed and an Atom feed. A comment waits until somebody approves it.

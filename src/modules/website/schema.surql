-- website, schema version 24: the order keeps an unspent discount separately.
-- Version 23 also accepts PayTR on a shop order. Existing orders stay as written.
-- website, schema version 22 (spec 179): a cart keeps the quote it sent to
-- payment (goods, delivery, discount, total, and each line's minor units). Place
-- writes that amount, so a listing price that moves later does not leave a
-- done payment with no order. A row written before this reads those fields
-- as none and is priced live. Schema 21 (spec 197) added the favicon, the
-- cookies bar, and head and footer code. A menu line may open in a new
-- window or sit in a mega menu. A page may stay out of the index. A
-- redirect is 301, 302, 404 or 308. A visitor is a hash of our own cookie
-- and the pages they opened; nothing is sent to a third party. A listing
-- may show a compare-at price. A row written before any of these reads the
-- new field as none or false. Every definition is OVERWRITE.
-- Applying this twice must change nothing. Write every definition OVERWRITE, so
-- raising schema_version in module.toml changes a database that already has
-- the old one.

-- The one site of the workspace. The id is `site`.
DEFINE TABLE OVERWRITE site SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE title ON site TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE description ON site TYPE option<string>;
DEFINE FIELD OVERWRITE domain ON site TYPE option<string>;
DEFINE FIELD OVERWRITE domain_verified ON site TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE theme ON site TYPE string DEFAULT 'default'
    ASSERT $value IN ['default', 'paper', 'night'];
DEFINE FIELD OVERWRITE created_at ON site TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON site TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE archived ON site TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON site TYPE int DEFAULT 1;
-- The cookies bar. Off until an admin turns it on. The choice is stored here.
DEFINE FIELD OVERWRITE cookies_bar ON site TYPE bool DEFAULT false;
-- A path on this site. An outside address is refused, so the icon is not a tracker.
DEFINE FIELD OVERWRITE favicon ON site TYPE option<string>
    ASSERT $value = NONE OR (
        string::len($value) > 1 AND string::len($value) <= 200
        AND string::starts_with($value, '/')
        AND !string::contains($value, '..')
        AND !string::contains($value, ' ')
    );
-- Markup an admin wrote for the head or the footer. A script is refused in
-- the save, and the column itself stays short.
DEFINE FIELD OVERWRITE head_code ON site TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 4000;
DEFINE FIELD OVERWRITE footer_code ON site TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 4000;
DEFINE EVENT OVERWRITE site_version_moves ON TABLE site
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"website.stale","field":"version"}' };

-- A page. The home page's slug is empty, so its path is `/`.
DEFINE TABLE OVERWRITE page SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE slug ON page TYPE string
    ASSERT $value = '' OR string::matches($value, '^[a-z0-9]+(-[a-z0-9]+)*$');
DEFINE FIELD OVERWRITE slug_key ON page TYPE string VALUE fn::fold_key(slug);
DEFINE FIELD OVERWRITE title ON page TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE description ON page TYPE option<string>;
DEFINE FIELD OVERWRITE canonical ON page TYPE option<string>;
DEFINE FIELD OVERWRITE hreflang ON page TYPE option<array<object>> FLEXIBLE;
DEFINE FIELD OVERWRITE published ON page TYPE bool DEFAULT false;
-- Left out of the sitemap and of robots.txt, and marked noindex.
DEFINE FIELD OVERWRITE noindex ON page TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON page TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON page TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE archived ON page TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON page TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE page_slug ON page FIELDS slug_key UNIQUE;
DEFINE EVENT OVERWRITE page_version_moves ON TABLE page
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"website.stale","field":"version"}' };

-- The menu. Replaced whole: no version, so a save deletes and writes again.
DEFINE TABLE OVERWRITE menu SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE label ON menu TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE path ON menu TYPE string;
DEFINE FIELD OVERWRITE position ON menu TYPE int ASSERT $value >= 0;
DEFINE FIELD OVERWRITE new_window ON menu TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE mega ON menu TYPE bool DEFAULT false;

-- A path that moves. `from` is a keyword, so the column is `from_path`.
DEFINE TABLE OVERWRITE redirect SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE from_path ON redirect TYPE string
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE to_path ON redirect TYPE string
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE permanent ON redirect TYPE bool DEFAULT true;
-- 301, 302, 404 or 308. A row written before this is read as 301 when it was
-- permanent, and 302 when it was not.
DEFINE FIELD OVERWRITE status ON redirect TYPE int DEFAULT 301
    ASSERT $value IN [301, 302, 404, 308];
DEFINE INDEX OVERWRITE redirect_from ON redirect FIELDS from_path UNIQUE;

-- One block of a page, in A2UI's style: a kind and a flexible body.
-- The body's level, when a heading has one, stays inside the object so it
-- is not a column of its own.
DEFINE TABLE OVERWRITE block SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE page ON block TYPE record<page>;
DEFINE FIELD OVERWRITE position ON block TYPE int ASSERT $value >= 0;
DEFINE FIELD OVERWRITE kind ON block TYPE string
    ASSERT $value IN ['heading', 'richText', 'image', 'productGrid', 'form', 'subscribe'];
DEFINE FIELD OVERWRITE body ON block TYPE object FLEXIBLE;

-- A web category. It may sit under another. A listing names one, or none.
DEFINE TABLE OVERWRITE shop_category SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON shop_category TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE slug ON shop_category TYPE string
    ASSERT string::matches($value, '^[a-z0-9]+(-[a-z0-9]+)*$');
DEFINE FIELD OVERWRITE slug_key ON shop_category TYPE string VALUE fn::fold_key(slug);
DEFINE FIELD OVERWRITE parent ON shop_category TYPE option<record<shop_category>>
    ASSERT $value = NONE OR (record::exists($value) AND $value != id);
DEFINE INDEX OVERWRITE shop_category_parent ON shop_category FIELDS parent;
DEFINE FIELD OVERWRITE created_at ON shop_category TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON shop_category TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE archived ON shop_category TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON shop_category TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE shop_category_slug ON shop_category FIELDS slug_key UNIQUE;
DEFINE EVENT OVERWRITE shop_category_version_moves ON TABLE shop_category
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"website.stale","field":"version"}' };

-- A product as the shop shows it. The product row stays the product module's.
-- Price is not here: a list price is another module's.
DEFINE TABLE OVERWRITE shop_listing SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE product ON shop_listing TYPE record<product>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE slug ON shop_listing TYPE string
    ASSERT string::matches($value, '^[a-z0-9]+(-[a-z0-9]+)*$');
DEFINE FIELD OVERWRITE slug_key ON shop_listing TYPE string VALUE fn::fold_key(slug);
DEFINE FIELD OVERWRITE description ON shop_listing TYPE option<string>;
DEFINE FIELD OVERWRITE images ON shop_listing TYPE array<string> DEFAULT [];
DEFINE FIELD OVERWRITE category ON shop_listing TYPE option<record<shop_category>>
    ASSERT $value = NONE OR record::exists($value);
DEFINE FIELD OVERWRITE published ON shop_listing TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE seo_title ON shop_listing TYPE option<string>;
DEFINE FIELD OVERWRITE seo_description ON shop_listing TYPE option<string>;
DEFINE FIELD OVERWRITE canonical ON shop_listing TYPE option<string>;
-- The shop's own price, in whole minor units. Absent means the feed skips the row.
-- It is not a sales list price. The product page shows it, and strikes the
-- compare-at price when that is higher.
DEFINE FIELD OVERWRITE price_kurus ON shop_listing TYPE option<int>
    ASSERT $value = NONE OR $value >= 0;
-- The compare-at price, in whole minor units. Drawn struck through when it is
-- higher than the price the visitor pays. None draws nothing.
DEFINE FIELD OVERWRITE compare_kurus ON shop_listing TYPE option<int>
    ASSERT $value = NONE OR $value >= 0;
-- new, sale, sold_out, or a short custom word. None draws nothing.
DEFINE FIELD OVERWRITE ribbon ON shop_listing TYPE option<string>
    ASSERT $value = NONE OR (
        string::len(string::trim($value)) > 0 AND string::len($value) <= 40
    );
-- How many of the product's own unit are in one shop unit: 500 grams, 6 pieces.
-- None draws no base-unit price. A fraction is a smaller unit, not a decimal.
DEFINE FIELD OVERWRITE content_qty ON shop_listing TYPE option<int>
    ASSERT $value = NONE OR ($value > 0 AND $value <= 1000000000);
DEFINE FIELD OVERWRITE created_at ON shop_listing TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON shop_listing TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE archived ON shop_listing TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON shop_listing TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE shop_listing_slug ON shop_listing FIELDS slug_key UNIQUE;
DEFINE INDEX OVERWRITE shop_listing_product ON shop_listing FIELDS product UNIQUE;
DEFINE EVENT OVERWRITE shop_listing_version_moves ON TABLE shop_listing
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"website.stale","field":"version"}' };

-- A blog. Posts hang off it. A draft post is not a reason to hide the blog.
DEFINE TABLE OVERWRITE blog SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON blog TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE slug ON blog TYPE string
    ASSERT string::matches($value, '^[a-z0-9]+(-[a-z0-9]+)*$');
DEFINE FIELD OVERWRITE slug_key ON blog TYPE string VALUE fn::fold_key(slug);
DEFINE FIELD OVERWRITE description ON blog TYPE option<string>;
DEFINE FIELD OVERWRITE created_at ON blog TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON blog TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE archived ON blog TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON blog TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE blog_slug ON blog FIELDS slug_key UNIQUE;
DEFINE EVENT OVERWRITE blog_version_moves ON TABLE blog
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"website.stale","field":"version"}' };

-- A tag a post may carry. Flat, like a web category.
DEFINE TABLE OVERWRITE blog_tag SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON blog_tag TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE slug ON blog_tag TYPE string
    ASSERT string::matches($value, '^[a-z0-9]+(-[a-z0-9]+)*$');
DEFINE FIELD OVERWRITE slug_key ON blog_tag TYPE string VALUE fn::fold_key(slug);
DEFINE FIELD OVERWRITE created_at ON blog_tag TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON blog_tag TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE archived ON blog_tag TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON blog_tag TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE blog_tag_slug ON blog_tag FIELDS slug_key UNIQUE;
DEFINE EVENT OVERWRITE blog_tag_version_moves ON TABLE blog_tag
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"website.stale","field":"version"}' };

-- A post. No published_at means a draft. A date in the future is not public yet.
-- The body is HTML cleaned before it is stored. feed and atom are not slugs:
-- those words are the feed addresses.
DEFINE TABLE OVERWRITE blog_post SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE blog ON blog_post TYPE record<blog>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE title ON blog_post TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 300;
DEFINE FIELD OVERWRITE slug ON blog_post TYPE string
    ASSERT string::matches($value, '^[a-z0-9]+(-[a-z0-9]+)*$')
    AND $value NOT IN ['feed', 'atom'];
DEFINE FIELD OVERWRITE slug_key ON blog_post TYPE string VALUE fn::fold_key(slug);
DEFINE FIELD OVERWRITE body ON blog_post TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 100000;
DEFINE FIELD OVERWRITE published_at ON blog_post TYPE option<datetime>;
DEFINE FIELD OVERWRITE created_at ON blog_post TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON blog_post TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE archived ON blog_post TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON blog_post TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE blog_post_address ON blog_post FIELDS blog, slug_key UNIQUE;
DEFINE EVENT OVERWRITE blog_post_version_moves ON TABLE blog_post
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"website.stale","field":"version"}' };

-- Which tags a post carries. A save deletes these and writes them again.
DEFINE TABLE OVERWRITE blog_tagging SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE post ON blog_tagging TYPE record<blog_post>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE tag ON blog_tagging TYPE record<blog_tag>
    ASSERT record::exists($value);
DEFINE INDEX OVERWRITE blog_tagging_pair ON blog_tagging FIELDS post, tag UNIQUE;

-- A visitor's comment. It stays pending until somebody approves it.
-- author and body are that person's (module.toml [[personal]]). Erased, each
-- becomes "Erased #n", which these rules still accept.
DEFINE TABLE OVERWRITE blog_comment SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE post ON blog_comment TYPE record<blog_post>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE author ON blog_comment TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE body ON blog_comment TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 4000;
DEFINE FIELD OVERWRITE status ON blog_comment TYPE string
    DEFAULT 'pending'
    ASSERT $value IN ['pending', 'approved', 'rejected'];
DEFINE FIELD OVERWRITE created_at ON blog_comment TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON blog_comment TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE blog_comment_version_moves ON TABLE blog_comment
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"website.stale","field":"version"}' };

-- A way the shop can send a product. No order is placed here, and no carrier
-- is called. The fee is a whole number of minor units. A region, when set, is a
-- name the page shows; an empty region is every place.
DEFINE TABLE OVERWRITE delivery_method SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON delivery_method TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE region ON delivery_method TYPE option<string>
    ASSERT $value = NONE OR (string::len(string::trim($value)) > 0 AND string::len($value) <= 200);
DEFINE FIELD OVERWRITE published ON delivery_method TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON delivery_method TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON delivery_method TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE archived ON delivery_method TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON delivery_method TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE delivery_method_version_moves ON TABLE delivery_method
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"website.stale","field":"version"}' };

-- One fee rule of a method. `from_value` is grams for weight and minor units for
-- an amount. A flat rule starts at zero. The fee is in minor units, zero or more.
DEFINE TABLE OVERWRITE delivery_band SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE method ON delivery_band TYPE record<delivery_method>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE position ON delivery_band TYPE int
    ASSERT $value >= 0;
DEFINE FIELD OVERWRITE kind ON delivery_band TYPE string
    ASSERT $value IN ['flat', 'weight', 'amount'];
DEFINE FIELD OVERWRITE from_value ON delivery_band TYPE int
    ASSERT $value >= 0;
DEFINE FIELD OVERWRITE fee_kurus ON delivery_band TYPE int
    ASSERT $value >= 0;

-- A published product a portal customer asked to keep. The subject is the
-- portal session's customer, not an account. One row per customer and listing.
DEFINE TABLE OVERWRITE wish SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE subject ON wish TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE listing ON wish TYPE record<shop_listing>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE created_at ON wish TYPE datetime DEFAULT time::now() READONLY;
-- Asked to be told when the product is back in stock (gap B19). Off unless
-- the customer asks on their own wish. `told_on` is the one day the mail went:
-- a second restock sends nothing more for this wish.
DEFINE FIELD OVERWRITE notify ON wish TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE told_on ON wish TYPE option<datetime>;
DEFINE INDEX OVERWRITE wish_once ON wish FIELDS subject, listing UNIQUE;

-- A forum. Questions hang off a published one. A draft is not on the site.
-- No karma and no tags. A portal customer asks, answers and votes.
DEFINE TABLE OVERWRITE forum SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON forum TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE slug ON forum TYPE string
    ASSERT string::matches($value, '^[a-z0-9]+(-[a-z0-9]+)*$');
DEFINE FIELD OVERWRITE slug_key ON forum TYPE string VALUE fn::fold_key(slug);
DEFINE FIELD OVERWRITE description ON forum TYPE option<string>;
DEFINE FIELD OVERWRITE published ON forum TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON forum TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON forum TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE archived ON forum TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON forum TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE forum_slug ON forum FIELDS slug_key UNIQUE;
DEFINE EVENT OVERWRITE forum_version_moves ON TABLE forum
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"website.stale","field":"version"}' };

-- A question. title, body and author are that person's (module.toml [[personal]]).
-- Hidden means a moderator took it off the public page. The author is the
-- portal session's customer, not a display name.
DEFINE TABLE OVERWRITE forum_question SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE forum ON forum_question TYPE record<forum>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE title ON forum_question TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 300;
DEFINE FIELD OVERWRITE slug ON forum_question TYPE string
    ASSERT string::matches($value, '^[a-z0-9]+(-[a-z0-9]+)*$');
DEFINE FIELD OVERWRITE slug_key ON forum_question TYPE string VALUE fn::fold_key(slug);
DEFINE FIELD OVERWRITE body ON forum_question TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 4000;
DEFINE FIELD OVERWRITE author ON forum_question TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 200;
-- Tags a question carries (gap B25): at most five, each a short lowercase
-- word or hyphenated phrase, checked where they are written.
DEFINE FIELD OVERWRITE tags ON forum_question TYPE array<string> DEFAULT []
    ASSERT array::len($value) <= 5;
DEFINE FIELD OVERWRITE hidden ON forum_question TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON forum_question TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON forum_question TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE forum_question_address ON forum_question FIELDS forum, slug_key UNIQUE;
DEFINE EVENT OVERWRITE forum_question_version_moves ON TABLE forum_question
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"website.stale","field":"version"}' };

-- An answer. body and author are that person's.
DEFINE TABLE OVERWRITE forum_answer SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE question ON forum_answer TYPE record<forum_question>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE body ON forum_answer TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 4000;
DEFINE FIELD OVERWRITE author ON forum_answer TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE hidden ON forum_answer TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON forum_answer TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON forum_answer TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE forum_answer_version_moves ON TABLE forum_answer
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"website.stale","field":"version"}' };

-- The answer the question's author accepted. Empty until then.
DEFINE FIELD OVERWRITE accepted ON forum_question TYPE option<record<forum_answer>>
    ASSERT $value = NONE OR record::exists($value);

-- One vote per person and target. direction is 1 or -1. The subject is the
-- portal customer, as on a wish, and is not shown on the page.
DEFINE TABLE OVERWRITE forum_vote SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE subject ON forum_vote TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE target_kind ON forum_vote TYPE string
    ASSERT $value IN ['question', 'answer'];
DEFINE FIELD OVERWRITE target ON forum_vote TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 40;
DEFINE FIELD OVERWRITE direction ON forum_vote TYPE int
    ASSERT $value = 1 OR $value = -1;
DEFINE FIELD OVERWRITE created_at ON forum_vote TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE forum_vote_once ON forum_vote FIELDS subject, target_kind, target UNIQUE;

-- A job posting. `opening` is the recruitment opening's id, kept as text so
-- this module does not point at that one. The applicant is written by the
-- site when somebody applies, and is not stored here. A draft is not on the
-- page. No file is asked.
DEFINE TABLE OVERWRITE job_posting SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE position ON job_posting TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE slug ON job_posting TYPE string
    ASSERT string::matches($value, '^[a-z0-9]+(-[a-z0-9]+)*$');
DEFINE FIELD OVERWRITE slug_key ON job_posting TYPE string VALUE fn::fold_key(slug);
DEFINE FIELD OVERWRITE description ON job_posting TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 4000;
DEFINE FIELD OVERWRITE opening ON job_posting TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 40;
DEFINE FIELD OVERWRITE published ON job_posting TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON job_posting TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON job_posting TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE archived ON job_posting TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON job_posting TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE job_posting_slug ON job_posting FIELDS slug_key UNIQUE;
DEFINE EVENT OVERWRITE job_posting_version_moves ON TABLE job_posting
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"website.stale","field":"version"}' };

-- A place a customer collects a product, hanging off a delivery method.
-- The product page offers a published point of a published method. Choosing
-- one names the order it is shown on. Nothing here is paid.
DEFINE TABLE OVERWRITE pickup_point SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE method ON pickup_point TYPE record<delivery_method>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE name ON pickup_point TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE city ON pickup_point TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE address ON pickup_point TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 400;
DEFINE FIELD OVERWRITE published ON pickup_point TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON pickup_point TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON pickup_point TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE archived ON pickup_point TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE version ON pickup_point TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE pickup_point_version_moves ON TABLE pickup_point
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"website.stale","field":"version"}' };

-- The pickup a product page chose for one order. `order_id` is the sales
-- order's id as text, so this module does not point at that table. One
-- order shows one place. Replacing the choice deletes the previous row.
DEFINE TABLE OVERWRITE collect_choice SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE listing ON collect_choice TYPE record<shop_listing>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE point ON collect_choice TYPE record<pickup_point>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE order_id ON collect_choice TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE chosen_at ON collect_choice TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE collect_choice_order ON collect_choice FIELDS order_id UNIQUE;

-- A saved mail, drawn from the same blocks as a page. The preview is the
-- mail-safe HTML. Nothing here is sent, and nothing is paid.
DEFINE TABLE OVERWRITE mail_template SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON mail_template TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE language ON mail_template TYPE string DEFAULT 'en'
    ASSERT $value IN ['en', 'tr', 'de'];
-- A ready theme the mail started from: plain, newsletter or announcement
-- (gap B36). The blocks are still the mail's own after that.
DEFINE FIELD OVERWRITE theme ON mail_template TYPE string DEFAULT 'plain'
    ASSERT $value IN ['plain', 'newsletter', 'announcement'];
DEFINE FIELD OVERWRITE created_at ON mail_template TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON mail_template TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE version ON mail_template TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE mail_template_version_moves ON TABLE mail_template
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"website.stale","field":"version"}' };

DEFINE TABLE OVERWRITE mail_block SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE template ON mail_block TYPE record<mail_template>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE position ON mail_block TYPE int ASSERT $value >= 0;
DEFINE FIELD OVERWRITE kind ON mail_block TYPE string
    ASSERT $value IN ['heading', 'richText', 'image', 'productGrid', 'form', 'subscribe'];
DEFINE FIELD OVERWRITE body ON mail_block TYPE object FLEXIBLE;

-- One address that asked for the newsletter. The confirm link and the stop
-- link are not stored: only a digest of each is. Consent is the source and,
-- once the address is confirmed, confirmed_at. Nothing here is paid.
DEFINE TABLE OVERWRITE subscriber SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE email ON subscriber TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE email_key ON subscriber TYPE string VALUE fn::fold_key(email);
DEFINE FIELD OVERWRITE status ON subscriber TYPE string
    ASSERT $value IN ['pending', 'confirmed', 'unsubscribed'];
DEFINE FIELD OVERWRITE source ON subscriber TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE requested_at ON subscriber TYPE datetime DEFAULT time::now();
DEFINE FIELD OVERWRITE confirmed_at ON subscriber TYPE option<datetime>;
DEFINE FIELD OVERWRITE unsubscribed_at ON subscriber TYPE option<datetime>;
DEFINE FIELD OVERWRITE confirm_kept ON subscriber TYPE string
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE stop_kept ON subscriber TYPE string
    ASSERT string::len($value) > 0;
DEFINE INDEX OVERWRITE subscriber_email ON subscriber FIELDS email_key UNIQUE;

-- The shop's checkout (gap B16). One cart per visitor cookie and one per
-- signed-in customer. Distance and preliminary pages are links the workspace
-- already published. The terms are the merchant's own words; this schema
-- stores no text of its own. The order is one row per cart.
DEFINE TABLE OVERWRITE shop_settings SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE distance_slug ON shop_settings TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[a-z0-9]+(-[a-z0-9]+)*$');
DEFINE FIELD OVERWRITE preliminary_slug ON shop_settings TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[a-z0-9]+(-[a-z0-9]+)*$');
DEFINE FIELD OVERWRITE remind_hours ON shop_settings TYPE int DEFAULT 4
    ASSERT $value >= 1 AND $value <= 168;
-- The merchant's terms, as they wrote them. None means checkout does not ask.
DEFINE FIELD OVERWRITE terms ON shop_settings TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 20000);
DEFINE FIELD OVERWRITE version ON shop_settings TYPE int DEFAULT 1;
DEFINE EVENT OVERWRITE shop_settings_version_moves ON TABLE shop_settings
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"website.stale","field":"version"}' };

DEFINE TABLE OVERWRITE shop_cart SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE visitor ON shop_cart TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 40);
DEFINE FIELD OVERWRITE customer ON shop_cart TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 200);
DEFINE FIELD OVERWRITE email ON shop_cart TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 254);
DEFINE FIELD OVERWRITE marketing ON shop_cart TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE address_name ON shop_cart TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 200);
DEFINE FIELD OVERWRITE address_line ON shop_cart TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 200);
DEFINE FIELD OVERWRITE address_city ON shop_cart TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 200);
DEFINE FIELD OVERWRITE address_country ON shop_cart TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 80);
DEFINE FIELD OVERWRITE address_zip ON shop_cart TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 20);
DEFINE FIELD OVERWRITE method ON shop_cart TYPE option<record<delivery_method>>;
DEFINE FIELD OVERWRITE distance_ok ON shop_cart TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE preliminary_ok ON shop_cart TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE touched_at ON shop_cart TYPE datetime;
DEFINE FIELD OVERWRITE reminded ON shop_cart TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE payment ON shop_cart TYPE option<string>
    ASSERT $value = NONE OR string::len($value) > 0;
-- The quote opened with the payment. None until then, and none again when a
-- failed attempt is released. Place writes these figures, not a later price.
DEFINE FIELD OVERWRITE quoted_goods_kurus ON shop_cart TYPE option<int>
    ASSERT $value = NONE OR $value >= 0;
DEFINE FIELD OVERWRITE quoted_delivery_kurus ON shop_cart TYPE option<int>
    ASSERT $value = NONE OR $value >= 0;
DEFINE FIELD OVERWRITE quoted_discount_kurus ON shop_cart TYPE option<int>
    ASSERT $value = NONE OR $value >= 0;
DEFINE FIELD OVERWRITE quoted_total_kurus ON shop_cart TYPE option<int>
    ASSERT $value = NONE OR $value > 0;
DEFINE FIELD OVERWRITE order_id ON shop_cart TYPE option<string>
    ASSERT $value = NONE OR string::len($value) > 0;
-- The loyalty code the visitor typed. Spent when the order is written, not
-- when it is typed. Empty is no code.
DEFINE FIELD OVERWRITE coupon ON shop_cart TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 60);
-- When the visitor accepted the shop's terms. None when the shop has none.
DEFINE FIELD OVERWRITE terms_accepted_at ON shop_cart TYPE option<datetime>;
-- Extra lines the shop asked for at checkout. None until the visitor types one.
DEFINE FIELD OVERWRITE extra_phone ON shop_cart TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 40);
DEFINE FIELD OVERWRITE extra_company ON shop_cart TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 200);
DEFINE FIELD OVERWRITE extra_note ON shop_cart TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 500);
-- The provider chosen on the payment step, paid on the review step.
DEFINE FIELD OVERWRITE chosen_provider ON shop_cart TYPE option<string>
    ASSERT $value = NONE OR $value IN ['demo', 'transfer', 'iyzico'];
DEFINE FIELD OVERWRITE version ON shop_cart TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE shop_cart_visitor ON shop_cart FIELDS visitor UNIQUE;
DEFINE INDEX OVERWRITE shop_cart_customer ON shop_cart FIELDS customer UNIQUE;
DEFINE EVENT OVERWRITE shop_cart_version_moves ON TABLE shop_cart
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"website.stale","field":"version"}' };

DEFINE TABLE OVERWRITE shop_cart_line SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE cart ON shop_cart_line TYPE record<shop_cart>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE listing ON shop_cart_line TYPE record<shop_listing>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE qty ON shop_cart_line TYPE int
    ASSERT $value >= 1 AND $value <= 999;
-- The amount in minor units for this line when the payment was opened. None until then.
DEFINE FIELD OVERWRITE quoted_unit_kurus ON shop_cart_line TYPE option<int>
    ASSERT $value = NONE OR $value > 0;
DEFINE FIELD OVERWRITE quoted_line_kurus ON shop_cart_line TYPE option<int>
    ASSERT $value = NONE OR $value > 0;
-- NONE is a line written before variants: it is the product's default, and
-- the cart fills the id in when it next touches the line (spec 187).
DEFINE FIELD OVERWRITE variant ON shop_cart_line TYPE option<record<product_variant>>;
-- Two sizes of one listing are two lines. NONE and a named variant do not
-- collide, so an old line and a new size can sit together until the old one
-- is filled in.
DEFINE INDEX OVERWRITE shop_cart_line_listing ON shop_cart_line FIELDS cart, listing, variant UNIQUE;

DEFINE TABLE OVERWRITE shop_order SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE cart ON shop_order TYPE string
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE payment ON shop_order TYPE string
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE provider ON shop_order TYPE string
    ASSERT $value IN ['demo', 'transfer', 'iyzico', 'paytr'];
DEFINE FIELD OVERWRITE goods_kurus ON shop_order TYPE int ASSERT $value >= 0;
DEFINE FIELD OVERWRITE delivery_kurus ON shop_order TYPE int ASSERT $value >= 0;
-- Whole minor units taken off the goods by a loyalty code. Nought when there is none.
DEFINE FIELD OVERWRITE discount_kurus ON shop_order TYPE int DEFAULT 0 ASSERT $value >= 0;
DEFINE FIELD OVERWRITE total_kurus ON shop_order TYPE int ASSERT $value > 0;
DEFINE FIELD OVERWRITE currency ON shop_order TYPE string
    ASSERT string::len($value) = 3;
DEFINE FIELD OVERWRITE method ON shop_order TYPE string
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE discount_unspent ON shop_order TYPE option<string>;
DEFINE FIELD OVERWRITE method_name ON shop_order TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE address_name ON shop_order TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 200);
DEFINE FIELD OVERWRITE address_line ON shop_order TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 200);
DEFINE FIELD OVERWRITE address_city ON shop_order TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 200);
DEFINE FIELD OVERWRITE address_country ON shop_order TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 80);
DEFINE FIELD OVERWRITE address_zip ON shop_order TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 20);
DEFINE FIELD OVERWRITE email ON shop_order TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 254);
DEFINE FIELD OVERWRITE coupon ON shop_order TYPE option<string>
    ASSERT $value = NONE OR (string::len($value) > 0 AND string::len($value) <= 60);
-- Copied from the cart when the order is written. None when terms were not required.
DEFINE FIELD OVERWRITE terms_accepted_at ON shop_order TYPE option<datetime>;
DEFINE FIELD OVERWRITE created_at ON shop_order TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE version ON shop_order TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE shop_order_cart ON shop_order FIELDS cart UNIQUE;
DEFINE EVENT OVERWRITE shop_order_version_moves ON TABLE shop_order
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"website.stale","field":"version"}' };

DEFINE TABLE OVERWRITE shop_order_line SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE order ON shop_order_line TYPE record<shop_order>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE listing ON shop_order_line TYPE string
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE name ON shop_order_line TYPE string
    ASSERT string::len(string::trim($value)) > 0;
DEFINE FIELD OVERWRITE qty ON shop_order_line TYPE int
    ASSERT $value >= 1 AND $value <= 999;
DEFINE FIELD OVERWRITE unit_kurus ON shop_order_line TYPE int ASSERT $value > 0;
DEFINE FIELD OVERWRITE line_kurus ON shop_order_line TYPE int ASSERT $value > 0;
-- NONE reads as the product's default variant (spec 187). An order written
-- before variants keeps its row; the read fills in which variant it was.
DEFINE FIELD OVERWRITE variant ON shop_order_line TYPE option<record<product_variant>>;

-- One use of a shop code. A single-use code's key is the code, so a second
-- order cannot take it. A code that may be used again is keyed by the order.
-- The row is written in the same transaction as the order: a refusal rolls
-- both back (spec 178).
DEFINE TABLE OVERWRITE shop_coupon_lock SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE once_key ON shop_coupon_lock TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 80;
DEFINE FIELD OVERWRITE code ON shop_coupon_lock TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 60;
DEFINE FIELD OVERWRITE order_id ON shop_coupon_lock TYPE string
    ASSERT string::len($value) > 0;
DEFINE FIELD OVERWRITE amount_kurus ON shop_coupon_lock TYPE int ASSERT $value >= 0;
DEFINE FIELD OVERWRITE created_at ON shop_coupon_lock TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE shop_coupon_lock_once ON shop_coupon_lock FIELDS once_key UNIQUE;

-- A partner's public page (spec 178, B18): the workspace chose to publish it,
-- and the words are the page's own. A partner id is a string, so this table
-- works where the partners module is absent.
DEFINE TABLE OVERWRITE website_partner SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON website_partner TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE slug ON website_partner TYPE string
    ASSERT string::matches($value, '^[a-z0-9]+(-[a-z0-9]+)*$');
DEFINE FIELD OVERWRITE slug_key ON website_partner TYPE string VALUE fn::fold_key(slug);
DEFINE FIELD OVERWRITE partner ON website_partner TYPE option<string>;
DEFINE FIELD OVERWRITE description ON website_partner TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 10000;
DEFINE FIELD OVERWRITE website ON website_partner TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE logo ON website_partner TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE published ON website_partner TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON website_partner TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON website_partner TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE version ON website_partner TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE website_partner_slug ON website_partner FIELDS slug_key UNIQUE;
DEFINE EVENT OVERWRITE website_partner_version_moves ON TABLE website_partner
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"website.stale","field":"version"}' };

-- A customer reference (spec 178, B19): the workspace chose to publish the
-- words a customer gave, and the order they appear in.
DEFINE TABLE OVERWRITE customer_reference SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE name ON customer_reference TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE slug ON customer_reference TYPE string
    ASSERT string::matches($value, '^[a-z0-9]+(-[a-z0-9]+)*$');
DEFINE FIELD OVERWRITE slug_key ON customer_reference TYPE string VALUE fn::fold_key(slug);
DEFINE FIELD OVERWRITE partner ON customer_reference TYPE option<string>;
DEFINE FIELD OVERWRITE quote ON customer_reference TYPE string
    ASSERT string::len(string::trim($value)) > 0 AND string::len($value) <= 10000;
DEFINE FIELD OVERWRITE logo ON customer_reference TYPE option<string>
    ASSERT $value = NONE OR string::len($value) <= 500;
DEFINE FIELD OVERWRITE position ON customer_reference TYPE int DEFAULT 0 ASSERT $value >= 0;
DEFINE FIELD OVERWRITE published ON customer_reference TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE created_at ON customer_reference TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE updated_at ON customer_reference TYPE datetime
    DEFAULT time::now()
    VALUE time::now();
DEFINE FIELD OVERWRITE version ON customer_reference TYPE int DEFAULT 1;
DEFINE INDEX OVERWRITE customer_reference_slug ON customer_reference FIELDS slug_key UNIQUE;
DEFINE EVENT OVERWRITE customer_reference_version_moves ON TABLE customer_reference
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"website.stale","field":"version"}' };

-- A site member's public profile (spec 178). The id is the member's. The
-- page is off until they turn it on. The picture is a path on this site or
-- an https address, never a script.
DEFINE TABLE OVERWRITE site_profile SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE published ON site_profile TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE picture ON site_profile TYPE option<string>
    ASSERT $value = NONE OR (
        string::len($value) <= 500
        AND (string::starts_with($value, '/') OR string::starts_with($value, 'https://'))
        AND !string::starts_with(string::lowercase($value), 'javascript:')
    );
DEFINE FIELD OVERWRITE version ON site_profile TYPE int DEFAULT 1;
DEFINE FIELD OVERWRITE created_at ON site_profile TYPE datetime DEFAULT time::now() READONLY;
DEFINE EVENT OVERWRITE site_profile_version_moves ON TABLE site_profile
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"website.stale","field":"version"}' };

-- The visitor's cookie choice (spec 197). The token is a hash of a cookie
-- this site set. Necessary is always on. Statistics and marketing are the
-- visitor's choice, and this site still loads no third-party tracker.
DEFINE TABLE OVERWRITE cookie_choice SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE token_hash ON cookie_choice TYPE string
    ASSERT string::len($value) = 64;
DEFINE FIELD OVERWRITE necessary ON cookie_choice TYPE bool DEFAULT true;
DEFINE FIELD OVERWRITE statistics ON cookie_choice TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE marketing ON cookie_choice TYPE bool DEFAULT false;
DEFINE FIELD OVERWRITE chosen_at ON cookie_choice TYPE datetime DEFAULT time::now();
DEFINE INDEX OVERWRITE cookie_choice_token ON cookie_choice FIELDS token_hash UNIQUE;

-- A visitor of the public site. The token is a hash. The country is two
-- letters when the request named one. No address and no outside identifier.
DEFINE TABLE OVERWRITE site_visitor SCHEMAFULL PERMISSIONS NONE;
DEFINE FIELD OVERWRITE token_hash ON site_visitor TYPE string
    ASSERT string::len($value) = 64;
DEFINE FIELD OVERWRITE country ON site_visitor TYPE option<string>
    ASSERT $value = NONE OR string::matches($value, '^[A-Z]{2}$');
DEFINE FIELD OVERWRITE first_at ON site_visitor TYPE datetime DEFAULT time::now() READONLY;
DEFINE FIELD OVERWRITE last_at ON site_visitor TYPE datetime DEFAULT time::now();
DEFINE INDEX OVERWRITE site_visitor_token ON site_visitor FIELDS token_hash UNIQUE;

DEFINE TABLE OVERWRITE site_visitor_page SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE visitor ON site_visitor_page TYPE record<site_visitor>
    ASSERT record::exists($value);
DEFINE FIELD OVERWRITE path ON site_visitor_page TYPE string
    ASSERT string::len($value) > 0 AND string::len($value) <= 200;
DEFINE FIELD OVERWRITE seen_at ON site_visitor_page TYPE datetime DEFAULT time::now() READONLY;
DEFINE INDEX OVERWRITE site_visitor_page_visitor ON site_visitor_page FIELDS visitor, seen_at;

-- Which extra lines checkout asks for. The key is phone, company or note.
DEFINE TABLE OVERWRITE shop_extra_field SCHEMAFULL PERMISSIONS FOR select FULL;
DEFINE FIELD OVERWRITE key ON shop_extra_field TYPE string
    ASSERT $value IN ['phone', 'company', 'note'];
DEFINE FIELD OVERWRITE key_fold ON shop_extra_field VALUE fn::fold_key(key);
DEFINE INDEX OVERWRITE shop_extra_field_key ON shop_extra_field FIELDS key_fold UNIQUE;
DEFINE FIELD OVERWRITE on ON shop_extra_field TYPE bool DEFAULT true;

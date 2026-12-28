//! The door every product built on the platform serves: the routes the web
//! client depends on (a screen by name, the one action route, the bell, files
//! in and out, an export, the dictionaries), the surface builder, the shell
//! (menu, palette, metrics) and which workspace a request is for.
//!
//! It lived in xlarge's own server until 2026-09-29, coupled to that build's
//! module list through five functions. A second product (Yerly) wanted to
//! serve the same client, so the five functions became a trait, `Product`,
//! and the server became this crate plus a thin binary (ADR 0031). Nothing a
//! module does changed: a module ships screens as data and actions through
//! the registry, and this is what turns them into a product.

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use xlarge_catalog::SurfaceDef;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Attachment;
use xlarge_platform::manifest::ModuleManifest;
use xlarge_platform::registry::Registry;

pub mod access;
pub mod company;
pub mod files;
pub mod guard;
pub mod health;
pub mod helper;
pub mod http;
pub mod jobs;
mod lost;
pub mod mount;
pub mod rate;
pub mod restore;
pub mod schedules;
pub mod screens;
pub mod second_step;
pub mod shell;
pub mod workspaces;
pub mod xmlrpc;

/// A screen the platform itself puts in the menu: screen, label, group, order
/// and icon. A module declares its own in its manifest; these belong to no
/// module, so the product declares them.
pub type NavItem = (&'static str, &'static str, &'static str, i32, &'static str);

/// A future a product's door action answers with.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// What arrived to be attached, shown to the product before anything is
/// recorded (spec 012).
#[derive(Debug, Clone, Copy)]
pub struct Arrived<'a> {
    /// The file's name, as the uploader's machine gave it.
    pub name: &'a str,
    /// The type the uploader's browser claims. A claim, not a fact: a page
    /// sent as a picture claims to be a picture.
    pub content_type: &'a str,
    /// The file's first bytes, at most `files::HEAD_BYTES`: what it is, read
    /// from what it is rather than from what it says.
    pub head: &'a [u8],
    pub size: usize,
    /// The record the uploader named.
    pub about: Option<&'a str>,
}

/// What the product records an upload as: its type, and the record it is
/// about, or none until the product's own action writes one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recorded {
    pub content_type: String,
    pub about: Option<String>,
}

/// What the door needs to know about the product it serves: which modules are
/// in this build and what they ship. Everything here is a question the
/// platform cannot answer by itself, because a build's module list is the
/// binary's.
pub trait Product: Send + Sync + 'static {
    /// Every action in this build, keyed by name, built fresh: the shell asks
    /// for one per request it answers.
    fn registry(&self) -> Result<Registry>;
    /// Every module in this build, as its manifest.
    fn manifests(&self) -> Result<Vec<ModuleManifest>>;
    /// The modules this product mounts by git at a pin, when it mounts any
    /// (spec 166). `None`, the default: a product with no modules.
    fn mount(&self) -> Option<&mount::Mount> {
        None
    }
    /// Every screen in this build: the platform's own, then each module's.
    fn surfaces(&self) -> Vec<(&'static str, &'static str)>;
    /// One screen by name, or `surface.unknown`.
    fn surface(&self, name: &str) -> Result<&'static str>;
    /// Every dictionary for one language, merged. Codes in, text out.
    fn dictionary(&self, language: &str) -> Result<serde_json::Value>;
    /// The words one screen needs, when a product can answer them: the shell
    /// plus that screen's module, or the whole dictionary. A product that has
    /// not split its words answers the whole one, which every screen can read.
    fn dictionary_for(&self, language: &str, screen: Option<&str>) -> Result<serde_json::Value> {
        let _ = screen;
        self.dictionary(language)
    }
    /// The screens one dictionary answer carries, so a client can keep them
    /// together. Empty means the whole dictionary, which every screen can read.
    fn screens_sharing(&self, screen: &str) -> Vec<&'static str> {
        let _ = screen;
        Vec::new()
    }
    /// A screen with every fill of its slots hung in (ADR 0025). A product
    /// with no slots returns the screen as it came.
    fn filled(&self, def: SurfaceDef, ctx: Option<&Ctx>) -> Result<SurfaceDef> {
        let _ = ctx;
        Ok(def)
    }
    /// Lines printed under a report's title that a module worked out for this
    /// sample (spec 097). A fill's own words are on the screen; a printed page
    /// does not run those reads, so the product is asked once the page is
    /// loaded. Empty, the default: the page prints only what its slots say.
    fn report_marks<'a>(
        &'a self,
        ctx: &'a Ctx,
        sample: &'a str,
        language: &'a str,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        let _ = (ctx, sample, language);
        Box::pin(async { Ok(Vec::new()) })
    }
    /// The screens the platform puts in the menu beside the modules' own.
    fn platform_nav(&self) -> &'static [NavItem];
    /// Every schema this product's modules apply to a workspace, beyond the
    /// platform's own: what a restore keeps and a boot leaves alone (spec
    /// 080). A product with no modules has none.
    fn schema_texts(&self) -> Vec<&'static str> {
        Vec::new()
    }
    /// Each module's key, build schema version and own schema file, beyond the
    /// platform's own (`identity::SCHEMA`). Boot uses this to tell which tables
    /// belong to a module whose stored schema version is newer than this build's,
    /// so an older server never removes a newer guard from them. A product that
    /// mounts modules gets this from `mount()` by default.
    fn module_schemas(&self) -> Result<Vec<(String, u32, &'static str)>> {
        let Some(mount) = self.mount() else {
            return Ok(Vec::new());
        };
        mount.module_schemas()
    }
    /// Bring this product's modules' tables in one workspace up to this
    /// build, after the platform's own, and say how many were applied.
    fn bring_up<'a>(&'a self, handle: &'a Handle) -> BoxFuture<'a, Result<usize>> {
        let _ = handle;
        Box::pin(async { Ok(0) })
    }
    /// Decide what to grant again and return the modules to name for the
    /// operator. The takeout's module names are untrusted and older takeouts
    /// supply no list.
    fn grant_restored<'a>(
        &'a self,
        db: &'a xlarge_platform::db::Db,
        handle: &'a Handle,
        tenant: &'a str,
        switched_on: Option<&'a [String]>,
        switched_off: &'a [String],
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        let _ = (db, handle, tenant, switched_on, switched_off);
        Box::pin(async { Ok(Vec::new()) })
    }
    /// What is somebody's personal data in this product's workspaces, which
    /// a restore erases again where the person asked to be forgotten after
    /// the takeout was made (spec 030). The platform's own, by default.
    fn personal(&self) -> Result<&'static xlarge_platform::erasure::Catalog> {
        platform_personal()
    }
    /// The menu's groups, in the order they are shown, each with its colour
    /// from the catalog's list. The first is where a person lands.
    fn groups(&self) -> &'static [(&'static str, &'static str)];
    /// What an upload is recorded as, or a refusal, asked before a byte of it
    /// is kept (spec 012). A product may take the type from the bytes, so a
    /// page sent as a picture is refused, and leave the record unwritten
    /// until its own action writes it. Asked again, with its own answer as
    /// the claim, whenever `files.attach` is called by anything else, so the
    /// answer has to be the same the second time: a rule that records a type
    /// taken from the bytes records that type when that type is claimed.
    /// xlarge's: the type and the record as sent.
    fn attach_rule<'a>(
        &'a self,
        ctx: &'a Ctx,
        arrived: Arrived<'a>,
    ) -> BoxFuture<'a, Result<Recorded>> {
        let _ = ctx;
        Box::pin(async move {
            Ok(Recorded {
                content_type: arrived.content_type.to_string(),
                about: arrived.about.map(str::to_string),
            })
        })
    }
    /// Whether an attachment may be read with no session at all: a product
    /// whose pictures are public says so here, reading the record the file is
    /// about through the workspace's handle, and the download route serves
    /// them to anybody. Nothing is public unless the product says it is.
    fn public_file<'a>(
        &'a self,
        handle: &'a Handle,
        attachment: &'a Attachment,
    ) -> BoxFuture<'a, Result<bool>> {
        let _ = (handle, attachment);
        Box::pin(async { Ok(false) })
    }
    /// Whether this person, signed in and allowed to read files, may read this
    /// one. xlarge's: any.
    fn may_read<'a>(
        &'a self,
        ctx: &'a Ctx,
        attachment: &'a Attachment,
    ) -> BoxFuture<'a, Result<bool>> {
        let _ = (ctx, attachment);
        Box::pin(async { Ok(true) })
    }
    /// Whether this person may list a workspace's files at all. xlarge's: yes.
    fn files_listed(&self, ctx: &Ctx) -> bool {
        let _ = ctx;
        true
    }
    /// The largest upload, in bytes; above it an upload is refused as
    /// `files.too_large`, with the limit in words. xlarge's: 25 MB.
    fn largest_upload(&self) -> usize {
        http::MOST_BYTES
    }
    /// The largest video upload, in bytes, on `POST /api/v1/media`. Zero, the
    /// default, turns that upload off (`files.media_off`) and leaves the
    /// ordinary limit alone. xlarge's: 64 MB unless the operator raises it.
    fn largest_media(&self) -> usize {
        0
    }
    /// Whether a stored file of this type is played in place on
    /// `GET /api/v1/media/{id}`. Anything else is `files.not_played`, and the
    /// ordinary download stays a download. Default: nothing is played.
    fn plays_in_place(&self, content_type: &str) -> bool {
        let _ = content_type;
        false
    }
    /// Whether a file of this type may be stored through the media upload.
    /// A PDF is played in place and still arrives through the ordinary door,
    /// so a video-sized body cannot be one. Default: nothing.
    fn is_media_upload(&self, content_type: &str) -> bool {
        let _ = content_type;
        false
    }
    /// The screen a stranger is shown before the door, when the product has
    /// one of its own (spec 029): what the product is, and its ways in — the
    /// code door, or one of its own door actions. Drawn with no session, so
    /// it reads nothing. `None`, the default: a stranger meets the door.
    fn front_screen(&self) -> Option<&'static str> {
        None
    }
    /// The address of the product's own page a stranger is sent to instead
    /// of the door or its front screen (Yerly's spec 027): static files the
    /// product's server serves at that path, such as `/tanitim/`, for what
    /// no screen of the catalog shows — a showcase, an animation. A path on
    /// the client's own server and nothing else; one that could lead to
    /// another site is not handed out. The address `/#sign-in` still opens
    /// the door, which is where such a page sends somebody who wants to sign
    /// in. `None`, the default.
    fn front_page(&self) -> Option<&'static str> {
        None
    }
    /// The key of a product whose people sign in with a second step: a code
    /// from an authenticator app after their password or e-mailed code (spec
    /// 031). Such a product's own first step calls
    /// `identity::sign_in_for_a_second_step`; the door then shows the two
    /// screens and takes the code. `None`, the default: one step.
    fn second_step(&self) -> Option<&xlarge_platform::second_step::Key> {
        None
    }
    /// The key a person's own authenticator app is sealed with (spec 035).
    /// A product that leaves the second step off but has a key lets its
    /// people turn it on for themselves and its owners require it of
    /// everybody; their first step then calls `identity::sign_in_as_asked`.
    /// The second step's own key, by default, so a product that turns it on
    /// for everybody says nothing more.
    fn sealing_key(&self) -> Option<&xlarge_platform::second_step::Key> {
        self.second_step()
    }
    /// How long a person's session lasts, by their role (spec 035): set when
    /// they sign in, with no refresh. Thirty days, the default.
    fn session_length(&self, role: xlarge_platform::identity::Role) -> chrono::Duration {
        let _ = role;
        chrono::Duration::days(xlarge_platform::identity::SESSION_DAYS)
    }
    /// Whether a session records the device it is used from, in this
    /// product's two words (`safari/iphone`, spec 037), for a product that
    /// lists a person's places they are signed in. One that lists none says
    /// no: the browser's string is then not read and nothing is written on
    /// the session (Yerly, through the company, 2026-10-09: the
    /// least data a product can keep). Yes, the default.
    fn records_devices(&self) -> bool {
        true
    }
    /// The workspace's own address, `https://acme.lab.example`, which a single
    /// sign-on provider sends the browser back to (spec 074). `None`, the
    /// default: the product offers no single sign-on.
    fn single_sign_on_returns_to(&self, tenant: &xlarge_platform::db::TenantId) -> Option<String> {
        let _ = tenant;
        None
    }
    /// What a door screen shows a stranger beyond its own words, put in its
    /// data model before it is drawn: xlarge's, the name on a workspace's
    /// single sign-on button (spec 074). Nothing, the default.
    fn at_the_door<'a>(
        &'a self,
        db: &'a Db,
        tenant: &'a xlarge_platform::db::TenantId,
    ) -> BoxFuture<'a, Result<serde_json::Map<String, serde_json::Value>>> {
        let _ = (db, tenant);
        Box::pin(async { Ok(serde_json::Map::new()) })
    }
    /// How many calls a stranger may make in a quarter of an hour, counted by
    /// address, to the reads the product opens to anybody (`<module>.public`,
    /// spec 032); above it, `door.slow_down`. Generous, because a carrier's
    /// network puts many phones behind one address.
    fn stranger_calls(&self) -> u32 {
        600
    }
    /// How many calls one guest's pass may make in a quarter of an hour,
    /// counted by the pass and never by address (spec 032): everybody at a
    /// restaurant shares its Wi-Fi. Above it, `door.slow_down`. Room for a
    /// table that is busy: every line anybody adds makes every phone at the
    /// table read the table again.
    fn guest_calls(&self) -> u32 {
        300
    }
    /// The help articles this build ships (spec 036), each a Markdown file
    /// with its front matter (`xlarge_platform::help`). None, the default: a
    /// product whose bubble, if it were on, would have nothing to read.
    fn help(&self) -> Vec<&'static str> {
        Vec::new()
    }
    /// An act that went through: every write a person or an agent made with
    /// a session, and every door action — a sign-in, a code asked for — that
    /// was answered, with that answer, which the product wrote itself and may
    /// read for the account it opened. Called after the act, and never able to
    /// undo it: a product that keeps a traffic record writes it here into its
    /// own table and says its own failures. Nothing, the default: a product
    /// keeps no traffic record (Yerly's spec 029).
    fn traffic<'a>(
        &'a self,
        db: &'a Db,
        act: Traffic,
        answer: Option<&'a serde_json::Value>,
    ) -> BoxFuture<'a, ()> {
        let _ = (db, act, answer);
        Box::pin(async {})
    }
    /// Whether an action is answered at the door, before there is a session:
    /// signing in, asking for a code, signing out.
    fn is_door_action(&self, name: &str) -> bool;
    /// One of those, answered.
    fn door_action<'a>(
        &'a self,
        db: &'a Db,
        tenant: &'a str,
        name: &'a str,
        input: serde_json::Value,
        token: Option<&'a str>,
        client: &'a str,
    ) -> BoxFuture<'a, Result<serde_json::Value>>;
}

/// One act through the door, as a product that keeps a traffic record is told
/// it (Yerly's spec 029: a hosting provider under Turkish Law 5651 keeps, for
/// a year, who acted, from which address and port, when, and what kind of
/// act). Never the path, the query, the input or the answer: what is written
/// down is the product's to choose from this.
#[derive(Debug, Clone)]
pub struct Traffic {
    pub tenant: xlarge_platform::db::TenantId,
    /// The account and the session that acted; none for a door action, such
    /// as a sign-in, whose own answer says what it opened.
    pub account: Option<String>,
    pub session: Option<String>,
    /// The action, by name: `auth.sign_in`, `shop.tab_add`.
    pub action: String,
    /// Who acted, as far as the server can tell (`http::caller_with_port`).
    pub client: crate::http::Client,
    pub at: chrono::DateTime<chrono::Utc>,
}

static PRODUCT: OnceLock<Box<dyn Product>> = OnceLock::new();

/// The platform's own personal data, read once: what a product with no
/// modules of its own erases.
fn platform_personal() -> Result<&'static xlarge_platform::erasure::Catalog> {
    use xlarge_platform::erasure::{Catalog, Source};
    static CATALOG: OnceLock<std::result::Result<Catalog, String>> = OnceLock::new();
    CATALOG
        .get_or_init(|| {
            let manifest = xlarge_platform::manifest().map_err(|err| err.code.to_string())?;
            Catalog::read(&[Source {
                manifest: &manifest,
                schema: vec![xlarge_platform::identity::SCHEMA],
            }])
            .map_err(|wrong| wrong.join("; "))
        })
        .as_ref()
        .map_err(|wrong| {
            tracing::error!(wrong = %wrong, "a personal declaration does not hold");
            AppError::internal("erasure.declarations_do_not_hold")
        })
}

/// The modules the product offers, as the platform's grants have to know them.
fn module_facts() -> Result<Vec<xlarge_platform::entitlement::ModuleFact>> {
    let schemas = product().module_schemas()?;
    Ok(product()
        .manifests()?
        .into_iter()
        .map(|manifest| xlarge_platform::entitlement::ModuleFact {
            tables: schemas
                .iter()
                .filter(|(key, _, _)| *key == manifest.key)
                .flat_map(|(_, _, text)| restore::tables_in(text))
                .collect(),
            key: manifest.key,
            depends_on: manifest.depends_on,
        })
        .collect())
}

/// Say which product this process serves. Once: a second call with the same
/// process is ignored, so every test fixture may say it.
pub fn install(product: impl Product) {
    if PRODUCT.set(Box::new(product)).is_ok() {
        // What the platform asks the product without knowing it: how long a
        // session lasts, and the key a person's app is sealed with (spec 035).
        xlarge_platform::identity::sessions_last(|role| crate::product().session_length(role));
        xlarge_platform::second_step::serve(xlarge_platform::second_step::Served {
            key: || crate::product().sealing_key(),
            everybody: || crate::product().second_step().is_some(),
            issuer: second_step::issuer,
        });
        xlarge_platform::sso::serve(xlarge_platform::sso::Served {
            returns_to: |tenant| crate::product().single_sign_on_returns_to(tenant),
        });
        // Which module needs which, and whose each table is: a grant stands
        // only with all it needs, and a call writes in no read-only module.
        xlarge_platform::entitlement::ask_the_build(module_facts);
        // The product's gate over what it mounted (spec 166): the registry
        // asks it after the role check, and the menu asks the same answer.
        xlarge_platform::registry::ask_product_gate(|ctx, action| {
            let mount = crate::product().mount()?;
            if mount.gate().is_some() && mount.covers_action(action) && !mount.permits(ctx) {
                mount.gate()
            } else {
                None
            }
        });
    }
}

/// The product's own front screen, when a product is installed and has one.
pub(crate) fn front_screen() -> Option<&'static str> {
    PRODUCT.get().and_then(|product| product.front_screen())
}

/// The product's own front page, when it names one that is a path on this
/// server: `/tanitim/`, never `//elsewhere.example` or `https://…`.
pub(crate) fn front_page() -> Option<&'static str> {
    PRODUCT
        .get()
        .and_then(|product| product.front_page())
        .filter(|page| is_a_path_here(page))
}

/// Whether an address is a path on the server it is read on, and nothing
/// that a browser would take to another site.
pub(crate) fn is_a_path_here(page: &str) -> bool {
    page.starts_with('/')
        && !page.starts_with("//")
        && !page.contains('\\')
        && !page.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// The product this process serves. A door with no product is a build error
/// somebody will meet on the first request, said as such.
pub fn product() -> &'static dyn Product {
    PRODUCT
        .get()
        .map(|boxed| boxed.as_ref())
        .unwrap_or_else(|| unreachable_product())
}

/// Whether this process has said which product it serves. A helper called
/// before `install` (a registry built by a test, say) gets what it can.
pub fn installed() -> bool {
    PRODUCT.get().is_some()
}

/// The product's actions, with the product's answers about files asked
/// around the platform's file actions (`files::answered_by_the_product`).
/// Whatever the door calls an action through is built here or given them.
pub fn registry() -> Result<Registry> {
    let mut registry = product().registry()?;
    files::answered_by_the_product(&mut registry)?;
    Ok(registry)
}

fn unreachable_product() -> &'static dyn Product {
    // Reached only by a binary that never called `install`. The message names
    // the fix; a panic here is a wiring error at boot, not a runtime fault.
    panic!("xlarge_door::install(product) was never called: the door serves no product")
}

/// Dials of the door that a test build turns down.
#[derive(Clone, Debug)]
pub struct Limits {
    /// How often an open stream is asked whether it may still be open: the
    /// longest a dismissal, a demotion or a suspended workspace can take to
    /// reach somebody who is listening rather than asking.
    pub pulse: std::time::Duration,
    /// As many rows as one exported file may carry. A file that stopped short
    /// says so.
    pub most_rows: usize,
    /// What one ordinary caller may ask a minute (spec 169): more than a
    /// person clicking through every page, far fewer than a script.
    pub ordinary_per_minute: u32,
    /// A search, an export, an upload or a list read that pages a whole table
    /// weighs on the database; this is what one caller may ask a minute.
    pub costly_per_minute: u32,
    /// What either bucket may hold at once, as a multiple of its minute: a
    /// screen opening several lists is one person, not a flood.
    pub burst: u32,
    /// How long an ordinary request or an export may take before the door
    /// answers for it.
    pub timeout: std::time::Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            pulse: std::time::Duration::from_secs(30),
            most_rows: 50_000,
            // The owner's numbers (the company's spec, 2026-11-01).
            ordinary_per_minute: 300,
            costly_per_minute: 30,
            burst: 2,
            timeout: std::time::Duration::from_secs(30),
        }
    }
}

impl Limits {
    /// A test that waits half a minute is a test nobody runs, and one that
    /// seeds fifty thousand rows is another; how often and how many are dials,
    /// that they are asked at all is the rule. The counts are effectively off:
    /// the suite asks hundreds of ordinary and costly things from one address,
    /// and a test about a count sets its own tight `Limits`.
    pub fn testing() -> Self {
        Self {
            pulse: std::time::Duration::from_millis(20),
            most_rows: 100,
            ordinary_per_minute: 100_000,
            costly_per_minute: 100_000,
            // Longer than the owner's: the walks on a machine busy with the
            // gate were answered `door.timed_out` while the work was sound
            // (29.11), and a read there has taken more than thirty seconds
            // (2.12). A test about the refusal sets its own short deadline, so
            // a hang still fails the suite rather than the day.
            timeout: xlarge_platform::db::TEST_BUDGET,
            ..Self::default()
        }
    }
}

/// The refusal a product's door answers a name it does not serve with.
pub fn not_a_door_action(name: &str) -> AppError {
    AppError::not_found("action.unknown").with("action", name)
}

#[cfg(test)]
mod tests {
    /// A product's front page is a path on this server, and an address a
    /// browser would take to another site is not one (Yerly's spec 027).
    #[test]
    fn a_front_page_is_a_path_here_and_nowhere_else() {
        for here in ["/tanitim/", "/", "/a/b.html", "/tanitim/#top"] {
            assert!(super::is_a_path_here(here), "{here}");
        }
        for elsewhere in [
            "tanitim/",
            "//evil.example/",
            "https://evil.example/",
            "/\\evil.example",
            "/a b",
            "/a\nb",
            "",
        ] {
            assert!(!super::is_a_path_here(elsewhere), "{elsewhere:?}");
        }
    }

    /// A walk on a busy machine must not be cut before the owner's own
    /// deadline: the suite used to answer `door.timed_out` after five seconds
    /// while the work was sound (29.11). A test about the refusal still sets
    /// its own short deadline (`guard.rs`).
    #[test]
    fn the_suites_deadline_is_not_shorter_than_production() {
        let suite = super::Limits::testing().timeout;
        let production = super::Limits::default().timeout;
        assert!(
            suite >= production,
            "the suite's {suite:?} deadline is shorter than production's {production:?}"
        );
    }
}

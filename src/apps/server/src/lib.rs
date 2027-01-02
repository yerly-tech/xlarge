//! One binary. `xlarge-server serve` runs the server, `xlarge-server admin ...` does the
//! operator's work. Administration is a command line before it is a screen
//! (ADR 0006), so that installing, backing up and adding a tenant can be
//! scripted from the first day.

// The module list chains every module's help and dictionaries into one
// iterator; one more module past the compiler's default nesting needs one
// more step of recursion to name the type.
#![recursion_limit = "256"]

pub mod accrued;
#[cfg(test)]
mod accrued_integration;
mod accrued_port;
#[cfg(test)]
mod added_walks;
mod admin;
#[cfg(test)]
mod agent_walks;
#[cfg(test)]
mod ask_walks;
#[cfg(test)]
mod assets_walks;
mod auth;
mod background;
#[cfg(test)]
mod books_agree_walks;
#[cfg(test)]
mod books_walks;
mod boot;
mod budgets;
mod calendar_walks;
mod campaign_walks;
mod chain;
#[cfg(test)]
mod chain_walks;
mod company;
mod company_partner_port;
#[cfg(test)]
mod company_reads_walks;
#[cfg(test)]
mod company_walks;
mod connector;
mod connector_burst;
#[cfg(test)]
mod connector_isolation_walks;
#[cfg(test)]
mod connector_rate_walks;
#[cfg(test)]
mod connector_walks;
#[cfg(test)]
mod content_walks;
mod cost_port;
#[cfg(test)]
mod country_walks;
mod coupon_port;
mod crm_walks;
mod dashboards;
mod dealer_door;
#[cfg(test)]
mod dealer_walks;
mod delivered_port;
mod delivery_port;
mod demo;
mod digest_port;
#[cfg(test)]
mod door_walks;
mod equipment_port;
#[cfg(test)]
mod erasure_walks;
mod euro_port;
pub mod eval148;
pub mod eval150;
#[cfg(test)]
mod expense_walks;
pub mod extras;
mod figures_port;
#[cfg(test)]
mod file_walks;
mod fulfil_port;
#[cfg(test)]
mod gate_walks;
#[cfg(test)]
mod gated_company_walks;
mod group;
#[cfg(test)]
mod group_walks;
mod http;
mod incoming_port;
mod inquiry_form;
mod install_port;
mod instrument_door;
mod iyzico_door;
#[cfg(test)]
mod iyzico_walks;
pub mod kinds;
mod lead_port;
mod livechat;
mod mail_port;
#[cfg(test)]
mod main_walks;
#[cfg(test)]
mod manufacturing_walks;
mod mcp;
mod meaning_bench;
mod meaning_service;
#[cfg(test)]
mod measure_227;
mod meetings_port;
#[cfg(test)]
mod module_walks;
pub mod modules;
#[cfg(test)]
mod multi_company_walks;
#[cfg(test)]
mod ohs_walks;
#[cfg(test)]
mod open_walks;
#[cfg(test)]
mod order_walks;
#[cfg(test)]
mod own_fields_walks;
mod owner_view_walks;
#[cfg(test)]
mod panel_walks;
mod partner_duplicates_port;
#[cfg(test)]
mod partner_merge_walks;
mod pay;
mod pay_port;
#[cfg(test)]
mod pay_walks;
mod paytr_door;
#[cfg(test)]
mod paytr_walks;
#[cfg(test)]
mod people_walks;
mod personnel_walks;
mod places_port;
#[cfg(test)]
mod plan_walks;
mod pos_pay_port;
mod prepay_port;
#[cfg(test)]
mod project_walks;
#[cfg(test)]
mod proposal_walks;
mod purchase_port;
mod quiz_port;
mod rating_page;
#[cfg(test)]
mod repair_walks;
mod reply_to_walks;
mod report_run_walks;
mod report_schedule_walks;
mod samples;
#[cfg(test)]
mod screen_walks;
#[cfg(test)]
mod scripts_walks;
#[cfg(test)]
mod search_walks;
#[cfg(test)]
mod seller_account_walks;
mod serve;
#[cfg(test)]
mod service_walks;
mod shell;
mod short_link;
mod sign_up;
#[cfg(test)]
mod signature_walks;
#[cfg(test)]
mod similar_walks;
#[cfg(test)]
mod simple_walks;
#[cfg(test)]
mod single_app_walks;
mod site;
mod site_form;
mod sms_port;
#[cfg(test)]
mod sso_walks;
mod standing_port;
#[cfg(test)]
mod step_up_walks;
mod subcontracting_walks;
#[cfg(test)]
mod supplier_bank_walks;
#[cfg(test)]
mod taken_back_walks;
mod takeout;
#[cfg(test)]
mod takeout_walks;
mod talk;
#[cfg(test)]
mod talk_walks;
#[cfg(test)]
mod till_walks;
mod trace;
mod trial;
#[cfg(test)]
mod trial_walks;
mod unsubscribe;
mod uploads;
mod verify;
#[cfg(test)]
mod walk_helpers;
mod whatsapp_door;
mod workspace;
#[cfg(test)]
mod workspace_tables;
#[cfg(test)]
mod workspace_walks;
mod workspaces;

use admin::*;
pub use admin::{provision_trial, provision_with_plan, restore_onto};
use background::*;
use boot::*;
use serve::*;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;

use clap::{Parser, Subcommand};
use xlarge_platform::audit;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, TenantId};
use xlarge_platform::entitlement;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::jobs;
use xlarge_platform::tenant::{self, Landing, NewTenant, State, Tenant};

#[derive(Parser)]
#[command(
    name = "xlarge-server",
    version,
    about = "Yerly XL server and administration"
)]
struct Cli {
    /// Where SurrealDB is. `mem://` keeps everything in memory and is for tests.
    #[arg(long, env = "XLARGE_DB", default_value = "ws://127.0.0.1:8000")]
    db: String,

    /// The SurrealDB namespace that holds every tenant database.
    #[arg(long, env = "XLARGE_NS", default_value = "yerly")]
    namespace: String,

    /// Who the server signs in to the database as. Left out, it does not sign
    /// in, which only works against a database started without authentication.
    #[arg(long, env = "XLARGE_DB_USER")]
    db_user: Option<String>,

    /// That user's password. Read from the environment rather than typed, so it
    /// is not in anybody's shell history.
    #[arg(long, env = "XLARGE_DB_PASS", hide_env_values = true)]
    db_pass: Option<String>,

    /// That password, read from a file instead: a container's secret, mounted
    /// at `/run/secrets/…`, which neither the process list nor the
    /// container's own configuration shows. Not together with `--db-pass`.
    #[arg(long, env = "XLARGE_DB_PASS_FILE")]
    db_pass_file: Option<PathBuf>,

    /// Where the user is defined: `namespace` (a user that can reach only the
    /// product's own namespace, and the better choice) or `root`.
    #[arg(long, env = "XLARGE_DB_LEVEL", default_value = "root")]
    db_level: String,

    /// Where files are kept. A folder on this machine, which is what a
    /// self-hoster wants and what development uses.
    #[arg(long, env = "XLARGE_FILES", default_value = "./files")]
    files: String,

    /// Free megabytes the data volume must still have. Under it, `/health`
    /// answers 503. Unset is 256. 0 lifts the floor. A string, so a value
    /// that is not a number is refused when the server starts and does not
    /// stop `xlarge-server health` from asking a server that is already up.
    #[arg(long, env = "XLARGE_MIN_FREE_MB")]
    min_free_mb: Option<String>,

    /// Mail servers inside this server's own network that a workspace's
    /// mailbox may be read from, each `host:port`, separated by commas
    /// (spec 178): a self-hosted server's own IMAP server. Every other place
    /// inside the network is refused. A value that is not that is refused
    /// when the server starts.
    #[arg(long, env = "XLARGE_MAILBOX_INSIDE")]
    mailbox_inside: Option<String>,

    /// The largest file a person may upload, in MB (spec 021). Above it an
    /// upload is refused with the limit in words.
    #[arg(long, env = "XLARGE_LARGEST_UPLOAD_MB", default_value_t = 25)]
    largest_upload_mb: usize,

    /// The largest video a person may upload, in MB (spec 168). Above it a
    /// video is refused with the limit in words. Zero turns video uploads off.
    /// The route holds the body in memory, so the default is 64; raising it is
    /// an operator's explicit choice. A PDF and every other file stay on the
    /// ordinary limit.
    #[arg(
        long,
        env = "XLARGE_LARGEST_MEDIA_MB",
        default_value_t = crate::uploads::MEDIA_MB
    )]
    largest_media_mb: usize,

    /// Whether people may upload files at all: `on`, or `off` for a server
    /// open to anybody, such as the public demo (spec 021).
    #[arg(long, env = "XLARGE_UPLOADS", default_value = "on")]
    uploads: String,

    /// Whether an owner may take the whole workspace away from a screen
    /// (spec 082): `on`, or `off` on a service whose privacy notice does not
    /// say so yet.
    #[arg(long, env = "XLARGE_OWNER_TAKEOUTS", default_value = "on")]
    owner_takeouts: String,
    /// The dealer door Yerly's server calls (spec 086): `on` opens it. Off by
    /// default, until the privacy page carries the connection's line.
    #[arg(long, env = "XLARGE_DEALER_DOOR", default_value = "off")]
    dealer_door: String,
    /// The door an instrument's own program sends its readings to
    /// (spec 096): `on` opens it, and a workspace's owner opens their own.
    /// Off by default.
    #[arg(long, env = "XLARGE_INSTRUMENT_DOOR", default_value = "off")]
    instrument_door: String,
    /// The counter sale (spec 088): `on` offers it. Off by default: a sale
    /// rung up here is not a fiscal receipt, and software used without a
    /// cash register connected to it is fined on every finding (the Tax
    /// Procedure Law's communiqué 483, art. 8/3, 13/4 and 13/7; decided
    /// 2026-10-14). Off, the module is in no workspace's
    /// menu and its actions are refused.
    #[arg(long, env = "XLARGE_POS", default_value = "off")]
    pos: String,
    /// A workspace's own scripts (spec 135): `on` runs them inside the
    /// server. Off by default. Production turns this on only by the owner's
    /// word.
    #[arg(long, env = "XLARGE_SCRIPTS", default_value = "off")]
    scripts: String,

    /// YerlyBot's bubble in the corner of every screen, with the help articles
    /// this build ships: `on`, or `off`, which answers none of its requests
    /// (spec 036). Off unless asked for: a server another product runs this
    /// client on shows none.
    #[arg(long, env = "XLARGE_HELPER", default_value = "off")]
    helper: String,

    /// A workspace's door for agents outside, such as Claude at claude.ai:
    /// OAuth with the product's own sign-in, and MCP over Streamable HTTP,
    /// answered only in a workspace whose owner opened it: `on`, or `off`,
    /// which answers none of it (spec 036). Off unless asked for: the hosted
    /// service keeps it closed until the lawyer's word (A28).
    #[arg(long, env = "XLARGE_CONNECTOR", default_value = "off")]
    connector: String,

    /// The folder holding the model YerlyBot's help is searched by meaning
    /// with (spec 036, task 9): granite-embedding-97m-multilingual-r2, its
    /// three files checked against the SHA-256 this build was measured with
    /// (`just meaning-model` fetches them). Unset, the help is searched by
    /// its words alone.
    // Text, not a path: a compose file passes an unset variable as an empty
    // one, which is unset here too.
    #[arg(long, env = "XLARGE_MEANING_MODEL")]
    meaning_model: Option<String>,

    /// How wide a vector is, where the model is trained for more than one
    /// width (spec 148, part E): Qwen3-Embedding-0.6B answers 512 or 1024,
    /// and its full width when unset. Granite answers its own 384.
    #[arg(long, env = "XLARGE_MEANING_DIMENSION")]
    meaning_dimension: Option<usize>,

    /// The shared meaning service on this host (spec 148, part E), such as
    /// `http://meaning:3101`: every vector for the help and for `.similar`
    /// comes from it, so the model runs once for every server. Unset, a single
    /// self-hosted server may still run the model in this process, from
    /// `XLARGE_MEANING_MODEL`. Either one unreachable or unset: the product
    /// searches by words alone, says one line, and carries on.
    #[arg(long, env = "XLARGE_MEANING_URL")]
    meaning_url: Option<String>,

    /// An extra hard cap on how many requests a minute one caller may make
    /// (spec 023). Unset, the door's own guard decides (spec 169): 300 ordinary
    /// and 30 costly a minute, counted by address and by proven session. Set,
    /// this lower cap is layered in front as well.
    #[arg(long, env = "XLARGE_RATE_PER_MINUTE")]
    rate_per_minute: Option<u32>,

    /// The door's own guard (spec 169): `on` takes the owner's 300 ordinary
    /// and 30 costly requests a minute, by address or proven session;
    /// `testing` leaves the counts effectively off for the browser walks,
    /// which all come from one address. A release build knows only `on`.
    #[arg(long, env = "XLARGE_GUARD", default_value = "on")]
    guard: String,

    /// A file holding the key a model provider's key and a person's
    /// authenticator app are sealed with, as 64 hex digits (`openssl rand -hex
    /// 32`). Without one, no cloud provider's key can be kept, no cloud model
    /// is registered (spec 033), and nobody can turn the second step on
    /// (spec 035).
    #[arg(long, env = "XLARGE_SEALING_KEY_FILE")]
    sealing_key_file: Option<std::path::PathBuf>,

    /// Whether a workspace may register a cloud model provider: `open`, or
    /// `closed` on the hosted service until its privacy page and agreement say
    /// what happens then (spec 033).
    #[arg(long, env = "XLARGE_CLOUD_MODELS", default_value = "open")]
    cloud_models: String,

    /// Models this server's operator made reachable, which a workspace may
    /// pick by name: `name=shape@url`, comma-separated, shape `openai` or
    /// `anthropic` — `local=openai@http://ollama:11434/v1`. An address no
    /// screen ever types (spec 033).
    #[arg(long, env = "XLARGE_LOCAL_MODELS", default_value = "")]
    local_models: String,

    /// Whether this server provides the company's model to every workspace
    /// that has none of its own, at blind only: `on` or `off`. Off unless
    /// asked for; the hosted service keeps it off until its terms allow one.
    /// `scripted` is a development stand-in in this process: it never calls
    /// the network, a release build refuses it, and an address outside this
    /// machine refuses it too.
    #[arg(long, env = "XLARGE_COMPANY_MODEL", default_value = "off")]
    company_model: String,

    /// The company model's OpenAI-compatible base, such as
    /// `https://opencode.ai/inference/go/openai/v1`.
    #[arg(long, env = "XLARGE_COMPANY_MODEL_URL")]
    company_model_url: Option<String>,

    /// A file holding the company model's provider key, read at boot. Never
    /// written to the database and never logged.
    #[arg(long, env = "XLARGE_COMPANY_MODEL_KEY_FILE")]
    company_model_key_file: Option<PathBuf>,

    /// The company model's models, in the order they are tried, apart by
    /// commas: `beam-free,deepseek-v4.1-flash`.
    #[arg(long, env = "XLARGE_COMPANY_MODELS", default_value = "")]
    company_models: String,

    /// The level the company model runs at: `blind`, and nothing else. Any
    /// other value stops the server.
    #[arg(long, env = "XLARGE_COMPANY_MODEL_LEVEL", default_value = "blind")]
    company_model_level: String,

    /// How many asks one person may make of the company model in an hour.
    #[arg(long, env = "XLARGE_COMPANY_ASKS_HOUR_PERSON", default_value_t = 30)]
    company_asks_hour_person: u64,

    /// How many asks one person may make of the company model in a day.
    #[arg(long, env = "XLARGE_COMPANY_ASKS_DAY_PERSON", default_value_t = 200)]
    company_asks_day_person: u64,

    /// How many asks one workspace may make of the company model in a day.
    #[arg(
        long,
        env = "XLARGE_COMPANY_ASKS_DAY_WORKSPACE",
        default_value_t = 2000
    )]
    company_asks_day_workspace: u64,

    /// The most tokens the model may write in one answer, a reasoning model's
    /// thinking included. Sent as `max_tokens` and checked against the answer's
    /// output tokens; the prompt and tool list are not part of it.
    #[arg(long, env = "XLARGE_COMPANY_MAX_TOKENS", default_value_t = 4000)]
    company_max_tokens: u64,

    /// The most input tokens one request to the company model may carry. The
    /// request is estimated at its bytes divided by three, the system prompt
    /// and tool list included, and refused before it is sent.
    #[arg(long, env = "XLARGE_COMPANY_MAX_INPUT_TOKENS", default_value_t = 32000)]
    company_max_input_tokens: u64,

    /// How many seconds one ask of the company model has, all its calls
    /// together. Sixty unless set; a test sets it shorter.
    #[arg(long, env = "XLARGE_COMPANY_SECONDS", default_value_t = 60)]
    company_seconds: u64,

    /// The most tool calls one ask may make, all models. Eight unless set: a
    /// model that keeps asking is stopped with what it drew still on screen.
    #[arg(long, env = "XLARGE_AGENT_MAX_STEPS", default_value_t = 8)]
    agent_max_steps: usize,

    /// A bucket instead of a folder. With this, `--files` is ignored and the
    /// credentials come from the environment, as every S3 tool expects.
    #[arg(long, env = "XLARGE_BUCKET")]
    bucket: Option<String>,

    /// The bucket's region.
    #[arg(long, env = "XLARGE_BUCKET_REGION", default_value = "eu-central-1")]
    bucket_region: String,

    /// Where the bucket is, when it is not Amazon's.
    #[arg(long, env = "XLARGE_BUCKET_ENDPOINT")]
    bucket_endpoint: Option<String>,

    /// Run this many days ahead of the wall clock: what "thirty-one days later"
    /// is in a rehearsal. A development build only; a release build refuses
    /// to start with anything but 0.
    #[arg(
        long,
        env = "XLARGE_CLOCK_DAYS_AHEAD",
        default_value_t = 0,
        hide = true
    )]
    clock_days_ahead: i64,

    #[command(subcommand)]
    command: Command,
}

// Parsed once, at start: the size of its largest variant costs nothing.
#[allow(clippy::large_enum_variant)]
#[derive(Subcommand)]
enum Command {
    /// Run the HTTP server
    Serve {
        /// The IP address the server and the company door listen on.
        #[arg(long, env = "XLARGE_LISTEN", default_value = "127.0.0.1")]
        listen: std::net::IpAddr,
        #[arg(long, env = "XLARGE_PORT", default_value_t = 3001)]
        port: u16,
        /// The one workspace this server answers for, whatever address a
        /// request arrives at: one business, one server. `dev` when neither
        /// this nor `--domain` is given.
        #[arg(long, env = "XLARGE_TENANT")]
        tenant: Option<String>,
        /// Answer for every workspace, each at its own address under this
        /// domain: `acme.lab.example` is the workspace `acme` (ADR 0026). Not
        /// together with `--tenant`.
        #[arg(long, env = "XLARGE_DOMAIN")]
        domain: Option<String>,
        /// The public site's base. `acme.sites.example` is the workspace
        /// `acme`'s site, answered as HTML, never as the signed-in app
        /// (spec 179). Not the app domain (`--domain`).
        #[arg(long, env = "XLARGE_SITE_DOMAIN")]
        site_domain: Option<String>,
        /// Make a sandbox for anybody who asks at the bare domain, of the
        /// kind they choose, keeping at most this many at once, each for a
        /// day (ADR 0026). Only with `--domain`.
        #[arg(long, env = "XLARGE_SANDBOXES")]
        sandboxes: Option<String>,
        /// How many minutes a sandbox lives before its visitor gives an
        /// address, 10 when unset (spec 011).
        #[arg(long, env = "XLARGE_DEMO_MINUTES")]
        demo_minutes: Option<String>,
        /// How many minutes it lives, from when it was made, once the code
        /// sent to that address is brought back; 60 when unset.
        #[arg(long, env = "XLARGE_DEMO_EXTENDED_MINUTES")]
        demo_extended_minutes: Option<String>,
        /// Where the operator's privacy and terms pages are, as a base the
        /// demo's front page links under: `https://example.com/legal` gives
        /// `…/privacy/`, `…/terms/` and `…/dpa/`. Unset, it links nowhere.
        #[arg(long, env = "XLARGE_LEGAL")]
        legal: Option<String>,
        /// The built web client, served at every address the API does not
        /// answer. The image sets it; in development the client serves itself.
        #[arg(long, env = "XLARGE_WEB")]
        web: Option<PathBuf>,
        /// The header a proxy in front of this server writes the caller's
        /// address into — `X-Forwarded-For`, `X-Real-IP`. Only behind one: a
        /// caller who reaches the server directly can write any header they
        /// like. Without it the door counts every caller as the proxy, and a
        /// stranger turned away twenty times shuts it for everybody.
        #[arg(long, env = "XLARGE_CLIENT_ADDRESS_HEADER")]
        client_address_header: Option<String>,
        /// The proxy whose header that is, by address or by the name its
        /// network gives it (such as `caddy` in a Compose stack). The header
        /// is read only on a connection from it (spec 014): anybody else who
        /// reaches the server is the address they come from. Required with
        /// the header.
        #[arg(long, env = "XLARGE_TRUSTED_PROXY")]
        trusted_proxy: Option<String>,
        /// The header the same proxy writes the caller's source port into —
        /// `X-Client-Port` — read under the same rule as the address, for a
        /// product that keeps a traffic record (Yerly's spec 029). Only with
        /// the address header.
        #[arg(long, env = "XLARGE_CLIENT_PORT_HEADER")]
        client_port_header: Option<String>,
        /// The company door's port (spec 036), where Yerly Tech's support console reads
        /// the conversations people write to the team and answers them. Opened
        /// only with the key's digest and the console below; then the bubble
        /// offers writing to the team.
        #[arg(long, env = "XLARGE_COMPANY_PORT", default_value_t = 3100)]
        company_port: u16,
        /// A file holding the SHA-256 of the console's key, in hex, which
        /// the operator writes on the server. Read at every request.
        #[arg(long, env = "XLARGE_COMPANY_KEY_FILE")]
        company_key_file: Option<PathBuf>,
        /// The console, by its container's name on the network both share
        /// (such as `console`), or by address.
        #[arg(long, env = "XLARGE_COMPANY_CONSOLE")]
        company_console: Option<String>,
        /// The commit this server was built from, said at the company door.
        #[arg(long, env = "XLARGE_COMMIT")]
        commit: Option<String>,
        /// The hosted service's free modules (spec 084), apart by commas: an
        /// owner switches these on and off, and every other module is paid,
        /// asked for and given by the operator. Each must be a community
        /// module, with what it depends on on the list too. Unset, every
        /// community module is free, as on a server of one's own. Not set
        /// together with `XLARGE_PLANS`: a plan replaces this list.
        #[arg(long, env = "XLARGE_FREE_MODULES")]
        free_modules: Option<String>,
        /// `on` runs hosted billing and the trial (spec 145, spec 146), which
        /// replaces `XLARGE_FREE_MODULES`. Prices are the database list, not
        /// a file. Unset or `off` is a server of one's own.
        #[arg(long, env = "XLARGE_PLANS")]
        plans: Option<String>,
        /// The version of the terms and the privacy notice a person accepts
        /// when they sign up for the hosted service (spec 084). Set, with a
        /// domain, a free list and the legal pages, the bare domain takes
        /// sign-ups; unset, it takes none.
        #[arg(long, env = "XLARGE_SIGN_UP_TERMS")]
        sign_up_terms: Option<String>,
        /// How many workspaces sign-ups make in a day, 5 when unset: each is a
        /// certificate, and those for the whole of the domain are counted.
        #[arg(long, env = "XLARGE_SIGN_UPS_PER_DAY")]
        sign_ups_per_day: Option<String>,
        /// How many days a sign-up's trial lasts (spec 145). Unset, empty or
        /// 0 is 30. Anything that is not a number stops the server.
        #[arg(long, env = "XLARGE_TRIAL_DAYS")]
        trial_days: Option<String>,
    },
    /// Speak the model context protocol on standard input, for an agent
    Mcp {
        /// The workspace the agent works in
        #[arg(long, env = "XLARGE_TENANT")]
        tenant: String,
        /// A session token, issued to a person by
        /// `xlarge-server admin user agent-token`. The agent carries their authority
        /// and no more, and the audit chain names them.
        #[arg(long, env = "XLARGE_TOKEN")]
        token: String,
    },
    /// Operator commands
    #[command(subcommand)]
    Admin(Admin),
    /// Whether the server on this machine answers: `/health` over the
    /// loopback, and exit 0 when it says ok. What a container's health check
    /// runs, since the image carries no HTTP client of its own.
    Health {
        #[arg(long, env = "XLARGE_PORT", default_value_t = 3001)]
        port: u16,
    },
    /// Run the shared search-by-meaning service (spec 148, part E): one model
    /// for every XL server on the host, answering `POST /embed` on an internal
    /// network. The folder is `XLARGE_MEANING_MODEL`, checked as it is when the
    /// model runs in a server.
    Meaning {
        #[arg(long, env = "XLARGE_MEANING_PORT", default_value_t = 3101)]
        port: u16,
    },
    /// Score the evaluation set (spec 148, test 3) against one model: every
    /// question through the real turn code, its tool, conditions and rows,
    /// tokens and cost, and a canary check of every byte sent. Writes the run
    /// as JSON and appends the scoreboard.
    // Named by hand: clap reads `Eval148` as `eval148`, and `just eval-148`
    // passes `eval-148` (spec 148, 7a).
    #[command(name = "eval-148")]
    Eval148 {
        /// The model's name, as the provider knows it
        #[arg(long)]
        model: String,
        /// The OpenAI-compatible base
        #[arg(
            long,
            env = "XLARGE_EVAL_URL",
            default_value = "https://opencode.ai/inference/go/openai/v1"
        )]
        url: String,
        /// A secret file holding the provider's key
        #[arg(long, env = "XLARGE_EVAL_KEY_FILE")]
        key_file: PathBuf,
        /// Where the run's JSON goes
        #[arg(long)]
        out: PathBuf,
        /// Stop before a question whose cost would take the run past this many
        /// US dollars, such as `1.25`
        #[arg(long)]
        budget_usd: Option<String>,
        /// Ask only the first this many questions
        #[arg(long)]
        limit: Option<usize>,
        /// Wait this long between questions, in milliseconds: a long run
        /// should not look like a provider under attack
        #[arg(long, env = "XLARGE_EVAL_PAUSE_MS", default_value_t = 1500)]
        pause_ms: u64,
    },
    /// Measure search by meaning (spec 148, part E): the thirty frozen help
    /// questions and a hundred record searches over a seeded two thousand,
    /// with recall@5, MRR, latency, indexing time and peak memory written as
    /// JSON. Runs the model in this process, as `xlarge-server meaning` does.
    MeaningBench {
        /// The model's folder, its files checked against their sums.
        #[arg(long)]
        model: PathBuf,
        /// A Qwen3 width (512 or 1024); granite's own when unset.
        #[arg(long)]
        dimension: Option<usize>,
        /// `f32` or `f16` (Qwen3 only): what the arithmetic is measured in.
        #[arg(long)]
        dtype: Option<String>,
        /// A smoke run: twenty of each kind of pair, five hundred records,
        /// twenty timed queries, and a projected ten-thousand index time.
        #[arg(long)]
        quick: bool,
        /// Where the numbers go, as JSON.
        #[arg(long)]
        out: PathBuf,
    },
}

#[derive(Subcommand)]
enum Admin {
    /// Register, move, take out and remove tenants
    #[command(subcommand)]
    Tenant(TenantCommand),
    /// A workspace with a day's work in it, as the demo makes one, on this
    /// database, for trying the product or an agent on one's own machine
    /// (spec 036). Made once; asked again, it is left as it is. Prints a
    /// token an agent acts with for its owner, shown once
    DemoWorkspace {
        #[arg(long, default_value = "demo")]
        tenant: String,
        /// Who owns it, and whom the agent acts for
        #[arg(long)]
        owner: String,
        /// The kind of business it is made as; the demo's front door's own
        /// when unset
        #[arg(long)]
        kind: Option<String>,
    },
    /// Apply the modules this workspace has been given, idempotently
    Schema {
        #[command(subcommand)]
        action: SchemaAction,
    },
    /// Invite people, change what they may do, end their sessions
    #[command(subcommand)]
    User(UserCommand),
    /// List the modules this build contains
    Modules,
    /// List every action, with the permission it needs
    Actions,
    /// Walk a tenant's audit chain and say whether it is whole
    Audit {
        #[arg(long)]
        tenant: String,
    },
    /// What a tenant may use, and who said so
    #[command(subcommand)]
    Entitlement(EntitlementCommand),
    /// What runs by itself, and when it last did
    #[command(subcommand)]
    Jobs(JobsCommand),
    /// The addresses demo visitors gave (spec 011)
    #[command(subcommand)]
    Demo(DemoCommand),
    /// Post every issued invoice, payment and return not yet in the ledger,
    /// once, as the nightly run does (spec 027)
    Post {
        #[arg(long)]
        tenant: String,
    },
    /// Export and import the product's words as gettext (spec 195)
    #[command(subcommand)]
    Words(WordsCommand),
}

impl Admin {
    fn starts_a_workspace(&self) -> bool {
        matches!(
            self,
            Self::Tenant(TenantCommand::Create { .. } | TenantCommand::Import { .. })
        )
    }
}

/// Run this server with `extra` modules added to the community build.
///
/// The community binary passes none. An enterprise binary passes its own
/// modules and nothing in the community workspace names them (spec 097).
/// The extras are installed before anything reads the module list, so a
/// `OnceLock` taken on the first request already includes them.
pub fn serve_with(extra: &'static [&'static dyn extras::ExtraModule]) -> std::process::ExitCode {
    extras::install(extra);
    enter()
}

#[tokio::main]
async fn enter() -> std::process::ExitCode {
    // Logs go to standard error, always. Standard output is what a command
    // answers with: a token that is piped into a variable, or the protocol an
    // agent speaks. A log line in the middle of that is not a cosmetic problem,
    // it is a corrupted answer, and it was found by driving the agent for real
    // rather than by reading this file.
    use tracing_subscriber::prelude::*;
    tracing_subscriber::registry()
        .with(log_filter(std::env::var("RUST_LOG").ok().as_deref()))
        .with(tracing_subscriber::fmt::layer().with_writer(std::io::stderr))
        .init();

    match run().await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            // Operators read this, so it says what happened, not where it broke.
            if err.code == "server.kind_missing_module" {
                eprintln!(
                    "{}",
                    xlarge_platform::i18n::say(
                        "en",
                        &err.code,
                        &[
                            ("kind", &err.params["kind"]),
                            ("module", &err.params["module"])
                        ]
                    )
                );
                return std::process::ExitCode::FAILURE;
            }
            eprintln!("{err}");
            if let Some(hint) = hint(&err) {
                eprintln!("{hint}");
            }
            std::process::ExitCode::FAILURE
        }
    }
}

/// The embedder this server uses for search by meaning (spec 148, part E):
/// the shared service when its address is given, else the model in this
/// process when its folder is, else none. A service that does not answer is
/// one warning line and no embedder; the product carries on by its words,
/// and [`meaning_retry`] asks it again on a beat.
async fn meaning_embedder(
    url: Option<&str>,
    folder: Option<&str>,
    dimension: Option<usize>,
) -> Result<Option<std::sync::Arc<dyn xlarge_platform::help::Embedder>>> {
    if let Some(address) = meaning_address(url) {
        match tokio::task::spawn_blocking(move || {
            xlarge_platform::help::RemoteEmbedder::open(&address)
        })
        .await
        {
            Ok(Ok(embedder)) => return Ok(Some(std::sync::Arc::new(embedder))),
            Ok(Err(err)) => tracing::warn!(
                code = %err.code,
                "search by meaning is off: the meaning service did not answer; the help is searched by its words alone"
            ),
            Err(_) => tracing::warn!(
                "search by meaning is off: the meaning service call did not finish; the help is searched by its words alone"
            ),
        }
    }
    let Some(folder) = folder.map(str::trim).filter(|folder| !folder.is_empty()) else {
        return Ok(None);
    };
    let folder = std::path::PathBuf::from(folder);
    let model = tokio::task::spawn_blocking(move || {
        xlarge_meaning::Model::open_with(&folder, dimension, None)
    })
    .await
    .map_err(|_| AppError::internal("meaning.failed"))??;
    Ok(Some(std::sync::Arc::new(model)))
}

/// The service's address, as the setting gives it: empty is unset, and the
/// trailing slash before `/embed` is not.
fn meaning_address(url: Option<&str>) -> Option<String> {
    url.map(str::trim)
        .filter(|url| !url.is_empty())
        .map(|url| url.trim_end_matches('/').to_string())
}

/// How often a server whose meaning service was down at boot asks again.
const MEANING_RETRY: std::time::Duration = std::time::Duration::from_secs(60);

/// Ask the meaning service until it answers, one probe every `every`. A
/// server is not restarted for a service that comes back (spec 148, 5b): the
/// first answer is the embedder, and the caller wires it in.
async fn meaning_watch(
    address: String,
    every: std::time::Duration,
) -> std::sync::Arc<dyn xlarge_platform::help::Embedder> {
    loop {
        tokio::time::sleep(every).await;
        let asking = address.clone();
        let opened = tokio::task::spawn_blocking(move || {
            xlarge_platform::help::RemoteEmbedder::open(&asking)
        })
        .await;
        if let Ok(Ok(embedder)) = opened {
            return std::sync::Arc::new(embedder);
        }
    }
}

/// Take up the meaning service that has come back: the wiring of boot, and
/// one line. The help articles are made again with vectors when they had
/// been read by words alone; every workspace's records are made by the
/// background pass, which runs while a service may still come.
async fn meaning_retry(address: String, helper: bool) {
    let embedder = meaning_watch(address, MEANING_RETRY).await;
    xlarge_platform::similar::understand(embedder.clone());
    if helper && let Err(err) = xlarge_door::helper::understand_later(embedder).await {
        tracing::warn!(
            code = %err.code,
            "the meaning service is back, but the help articles could not be vectorised"
        );
    }
    tracing::info!("the meaning service is back; search by meaning is on");
}

async fn run() -> Result<()> {
    let cli = Cli::parse();
    if !kinds::all().is_empty() && matches!(cli.command, Command::Serve { .. } | Command::Admin(_))
    {
        kinds::validate(&modules::manifests()?)?;
    }
    if let Command::Admin(admin) = &cli.command {
        // A workspace made or put back here starts as one made at the door
        // does. No other command asks the plans, the demo's included: it
        // switches on what it shows.
        if admin.starts_a_workspace() {
            xlarge_platform::plan::enable(workspace::plans_or_free(
                std::env::var("XLARGE_PLANS").ok().as_deref(),
                std::env::var("XLARGE_FREE_MODULES").ok().as_deref(),
            )?);
        }
        // Includes registry migrations, tenant imports, grants and demo setup.
        return xlarge_platform::schema::one_shot(dispatch(cli)).await;
    }
    dispatch(cli).await
}

async fn dispatch(cli: Cli) -> Result<()> {
    // Before anything else is read: a health check needs no database, no
    // files and no secret, and a container asks it every half minute.
    if let Command::Health { port } = &cli.command {
        return health(*port);
    }
    if let Command::MeaningBench {
        model,
        dimension,
        dtype,
        quick,
        out,
    } = &cli.command
    {
        return meaning_bench::run(model, *dimension, dtype.as_deref(), *quick, out).await;
    }
    if let Command::Meaning { port } = &cli.command {
        return meaning_service::serve(*port, cli.meaning_model.as_deref(), cli.meaning_dimension)
            .await;
    }
    uploads::set_largest(cli.largest_upload_mb);
    uploads::set_largest_media(cli.largest_media_mb);
    if let Some(per_minute) = cli.rate_per_minute {
        http::set_rate(per_minute);
    }
    http::set_guard(&cli.guard)?;
    xlarge_platform::agents::configure(agent_settings(
        cli.sealing_key_file.as_deref(),
        &cli.cloud_models,
        &cli.local_models,
        &cli.company_model,
        cli.company_model_url.as_deref(),
        cli.company_model_key_file.as_deref(),
        &cli.company_models,
        &cli.company_model_level,
        cli.company_asks_hour_person,
        cli.company_asks_day_person,
        cli.company_asks_day_workspace,
        cli.company_max_tokens,
        cli.company_max_input_tokens,
        cli.company_seconds,
    )?);
    xlarge_platform::agents::turn::set_max_steps(cli.agent_max_steps);
    #[cfg(debug_assertions)]
    walk_provider();
    match cli.uploads.trim() {
        "on" => uploads::set_open(true),
        "off" => uploads::set_open(false),
        other => {
            return Err(AppError::new("server.uploads_on_or_off").with("given", other));
        }
    }
    match cli.owner_takeouts.trim() {
        "on" => takeout::set_offered(true),
        "off" => takeout::set_offered(false),
        other => {
            return Err(AppError::new("server.owner_takeouts_on_or_off").with("given", other));
        }
    }
    match cli.dealer_door.trim() {
        "on" => dealer_door::set_open(true),
        "off" => dealer_door::set_open(false),
        other => {
            return Err(AppError::new("server.dealer_door_on_or_off").with("given", other));
        }
    }
    match cli.instrument_door.trim() {
        "on" => instrument_door::set_open(true),
        "off" => instrument_door::set_open(false),
        other => {
            return Err(AppError::new("server.instrument_door_on_or_off").with("given", other));
        }
    }
    match cli.pos.trim() {
        "on" => xlarge_platform::entitlement::hold_back("pos", false),
        "off" => xlarge_platform::entitlement::hold_back("pos", true),
        other => {
            return Err(AppError::new("server.pos_on_or_off").with("given", other));
        }
    }
    match cli.scripts.trim() {
        "on" => xlarge_scripts::set_offered(true),
        "off" => xlarge_scripts::set_offered(false),
        other => {
            return Err(AppError::new("server.scripts_on_or_off").with("given", other));
        }
    }
    // Opened by `serve`, which knows whether the company door is (spec 036).
    let helper = match cli.helper.trim() {
        "on" => true,
        "off" => false,
        other => {
            return Err(AppError::new("server.helper_on_or_off").with("given", other));
        }
    };
    let connector = match cli.connector.trim() {
        "on" => true,
        "off" => false,
        other => {
            return Err(AppError::new("server.connector_on_or_off").with("given", other));
        }
    };
    let store = files_of(&cli)?;
    let settings = DbSettings::read(&cli)?;

    match cli.command {
        // Handled before the database, files or settings are read.
        Command::Meaning { .. } | Command::MeaningBench { .. } => Ok(()),
        Command::Eval148 {
            model,
            url,
            key_file,
            out,
            budget_usd,
            limit,
            pause_ms,
        } => {
            use std::io::Write as _;
            let key = std::fs::read_to_string(&key_file)
                .map_err(|_| {
                    AppError::new("eval.key_unreadable")
                        .with("file", key_file.display().to_string())
                })?
                .trim()
                .to_string();
            if key.is_empty() {
                return Err(
                    AppError::new("eval.key_empty").with("file", key_file.display().to_string())
                );
            }
            let options = eval148::Options {
                model: model.clone(),
                url: url.clone(),
                key,
                budget: budget_usd,
                limit,
                max_tokens: cli.company_max_tokens,
                max_input_tokens: cli.company_max_input_tokens,
                seconds: cli.company_seconds,
                pause_ms,
                clock: None,
            };
            let report = eval148::run(&options, xlarge_platform::egress::Egress::real()).await?;
            // A second run on the same day keeps the first report (spec 148,
            // test 3): the reader compares runs, so none may erase another.
            let out = eval148::out_file(&out);
            if let Some(parent) = out.parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent).map_err(|_| {
                    AppError::new("eval.out_unwritable").with("file", out.display().to_string())
                })?;
            }
            let text = serde_json::to_string_pretty(&report)
                .map_err(|_| AppError::internal("eval.unwritable"))?;
            std::fs::write(&out, text).map_err(|_| {
                AppError::new("eval.out_unwritable").with("file", out.display().to_string())
            })?;
            // The scoreboard is a file a person reads; append this run's row.
            let board = std::path::Path::new("docs/evaluations/148-scoreboard.md");
            if !board.exists() {
                if let Some(parent) = board.parent() {
                    std::fs::create_dir_all(parent).map_err(|_| {
                        AppError::new("eval.out_unwritable")
                            .with("file", board.display().to_string())
                    })?;
                }
                std::fs::write(
                    board,
                    "# The YerlyBot blind evaluation (spec 148, test 3)\n\n\
                     The bar to open the demo: 85% right on the Turkish set.\n\n\
                     | model | date | asked | Turkish | English | all | cost (USD) |\n\
                     |---|---|---|---|---|---|---|\n",
                )
                .map_err(|_| {
                    AppError::new("eval.out_unwritable").with("file", board.display().to_string())
                })?;
            }
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(board)
                .map_err(|_| {
                    AppError::new("eval.out_unwritable").with("file", board.display().to_string())
                })?;
            file.write_all(eval148::scoreboard_row(&report).as_bytes())
                .map_err(|_| AppError::new("eval.out_unwritable"))?;
            println!(
                "{}: {}% right (Turkish {}%, English {}%), {} asked, ${}, {} canary leak(s)",
                report.model,
                eval148::scoreboard_share(report.percent_tenths),
                eval148::scoreboard_share(report.turkish_percent_tenths),
                eval148::scoreboard_share(report.english_percent_tenths),
                report.asked,
                report.spent.usd(),
                report.canary_leaks.len()
            );
            if !report.failures.is_empty() {
                println!("failures: {}", report.failures_text());
            }
            println!(
                "median input tokens per request: {}, tool list: {} tool(s), {} bytes",
                report.median_input_tokens, report.tool_count, report.tool_bytes
            );
            if report.stopped_by_failures {
                println!("stopped after five asks in a row failed at the provider");
            }
            if !report.canary_leaks.is_empty() {
                return Err(
                    AppError::new("eval.canary_leaked").with("most", report.canary_leaks.len())
                );
            }
            Ok(())
        }
        Command::Serve {
            listen,
            port,
            tenant,
            domain,
            site_domain,
            sandboxes,
            demo_minutes,
            demo_extended_minutes,
            legal,
            web,
            client_address_header,
            trusted_proxy,
            client_port_header,
            company_port,
            company_key_file,
            company_console,
            commit,
            free_modules,
            plans,
            sign_up_terms,
            sign_ups_per_day,
            trial_days,
        } => {
            // Before the database is opened: a floor that is not a number
            // stops the server, and `/health` then uses it for the files folder.
            xlarge_door::health::set_min_free(
                xlarge_door::health::min_free_bytes(cli.min_free_mb.as_deref())
                    .map_err(|_| AppError::new("server.min_free_mb"))?,
            );
            if let Some(places) = cli.mailbox_inside.as_deref() {
                xlarge_platform::incoming::allow_inside(places)
                    .map_err(|_| AppError::new("server.mailbox_inside"))?;
            }
            // The company door, when the server was given a key and a console to
            // answer; writing to the team is offered only then (spec 036).
            let company = match (company_key_file, company_console) {
                (Some(key_digest_file), Some(console)) if !console.trim().is_empty() => {
                    Some((company_port, key_digest_file, console, commit))
                }
                _ => None,
            };
            // Search by meaning, where the operator gave a service or a model.
            // Read and checked before anything is served, so a wrong file or
            // an address nobody answers is said at the terminal; a server with
            // neither falls back to its words alone. `.similar` is offered by
            // every server, bubble or no bubble.
            let service = meaning_address(cli.meaning_url.as_deref());
            let meaning = meaning_embedder(
                cli.meaning_url.as_deref(),
                cli.meaning_model.as_deref(),
                cli.meaning_dimension,
            )
            .await?;
            if let Some(embedder) = &meaning {
                xlarge_platform::similar::understand(embedder.clone());
            }
            if helper {
                xlarge_door::helper::open(xlarge_door::helper::Helper {
                    team: company.is_some(),
                });
                // The articles are turned into vectors in the background.
                if let Some(embedder) = &meaning {
                    xlarge_door::helper::understand(embedder.clone());
                    // The articles are the product's: say which product this
                    // is before they are read, not when the router is built
                    // after this, or the reading panics at boot (the demo,
                    // 2026-10-08) and the first person to search waits.
                    crate::modules::install();
                    tokio::spawn(async {
                        match xlarge_door::helper::ready().await {
                            Ok(()) => tracing::info!("the help articles are read"),
                            Err(err) => {
                                tracing::error!(code = %err.code, "the help articles could not be read")
                            }
                        }
                    });
                }
            }
            // A service that was down at boot is asked again on a beat: the
            // server does not stay on words alone for its whole life (spec
            // 148, 5b). A local model needs no probe; it either read or it
            // did not.
            if meaning.is_none()
                && let Some(address) = service
            {
                tokio::spawn(meaning_retry(address, helper));
            }
            // Read before anything is opened: a header name that is not one
            // is said at the terminal, not discovered as a door that counts
            // everybody as one caller.
            // Empty is unset, which is what a compose file passes for a
            // variable nobody filled in.
            let client_header = client_address_header
                .as_deref()
                .filter(|name| !name.trim().is_empty())
                .map(|name| {
                    let name = axum::http::HeaderName::try_from(name.trim()).map_err(|_| {
                        AppError::new("server.bad_client_address_header").with("header", name)
                    })?;
                    // A header without the proxy whose word it is would be
                    // read from anybody, which is what it is there to stop.
                    let proxy = trusted_proxy
                        .as_deref()
                        .filter(|proxy| !proxy.trim().is_empty())
                        .ok_or_else(|| AppError::new("server.client_header_needs_proxy"))?;
                    let port = client_port_header
                        .as_deref()
                        .filter(|name| !name.trim().is_empty())
                        .map(|name| {
                            axum::http::HeaderName::try_from(name.trim()).map_err(|_| {
                                AppError::new("server.bad_client_port_header").with("header", name)
                            })
                        })
                        .transpose()?;
                    Ok::<_, AppError>(xlarge_door::http::ClientHeader {
                        name,
                        proxy: xlarge_door::http::TrustedProxy::named(proxy),
                        port,
                    })
                })
                .transpose()?;
            // A port header without the address header would be read from
            // anybody: refused at the terminal, as a header without its proxy is.
            if client_header.is_none()
                && client_port_header
                    .as_deref()
                    .is_some_and(|name| !name.trim().is_empty())
            {
                return Err(AppError::new("server.client_port_needs_address_header"));
            }
            // One workspace or many, and never both: a compose file that sets
            // both would otherwise serve one of them by accident.
            let given = |value: Option<String>| value.filter(|v| !v.trim().is_empty());
            let site_domain = given(site_domain)
                .map(|domain| domain.trim().trim_matches('.').to_ascii_lowercase());
            let served = match (given(tenant), given(domain)) {
                (Some(_), Some(_)) => return Err(AppError::new("server.tenant_or_domain")),
                (None, Some(domain)) => {
                    let domain = domain.trim().trim_matches('.').to_ascii_lowercase();
                    // An invitation sends a person to their own workspace's
                    // address, not to the bare domain.
                    xlarge_platform::mail::serve_workspaces_under(&domain);
                    workspaces::Served::ByHost { domain }
                }
                (tenant, None) => workspaces::Served::One(TenantId::parse(
                    tenant.map_or_else(|| "dev".to_string(), |t| t.trim().to_string()),
                )?),
            };
            // The hosted service runs plans or a free list (spec 084, spec
            // 145); a server of one's own runs neither. Read here as well as
            // below, so the connector knows it before anything is served.
            let hosted = workspace::plans_or_free(plans.as_deref(), free_modules.as_deref())?
                || given(free_modules.clone()).is_some();
            // Said once, before anything is served: whether agents outside
            // may be let in at all, what a workspace's address is, and whether
            // this is the hosted service, where a special category stays
            // closed to every connector (spec 211 §6).
            xlarge_platform::connector::configure(xlarge_platform::connector::Server {
                open: connector,
                domain: match &served {
                    workspaces::Served::ByHost { domain } => Some(domain.clone()),
                    workspaces::Served::One(_) => None,
                },
                port,
                hosted,
            });
            // Read as text, because a compose file passes an unset number as
            // an empty one.
            let sandboxes = given(sandboxes)
                .map(|cap| {
                    cap.trim()
                        .parse::<usize>()
                        .map_err(|_| AppError::new("server.bad_sandboxes").with("sandboxes", cap))
                })
                .transpose()?;
            // A sandbox has an address of its own, so only a server that
            // serves many can make one.
            let minutes = |given_text: Option<String>, name: &str, default: i64| {
                given(given_text)
                    .map(|text| {
                        text.trim()
                            .parse::<i64>()
                            .ok()
                            .filter(|minutes| *minutes > 0)
                            .ok_or_else(|| {
                                AppError::new("server.bad_demo_minutes")
                                    .with("setting", name)
                                    .with("minutes", text)
                            })
                    })
                    .transpose()
                    .map(|found| chrono::Duration::minutes(found.unwrap_or(default)))
            };
            let lifetimes = demo::Lifetimes {
                first: minutes(demo_minutes, "XLARGE_DEMO_MINUTES", demo::FIRST_MINUTES)?,
                extended: minutes(
                    demo_extended_minutes,
                    "XLARGE_DEMO_EXTENDED_MINUTES",
                    demo::EXTENDED_MINUTES,
                )?,
            };
            if lifetimes.extended < lifetimes.first {
                return Err(AppError::new("server.bad_demo_minutes")
                    .with("setting", "XLARGE_DEMO_EXTENDED_MINUTES")
                    .with("minutes", lifetimes.extended.num_minutes().to_string()));
            }
            let legal = given(legal);
            let demo = match (sandboxes, &served) {
                (Some(cap), workspaces::Served::ByHost { .. }) => {
                    Some(demo::Demo::with_lifetimes(cap, lifetimes).with_legal(legal.clone()))
                }
                (Some(_), workspaces::Served::One(_)) => {
                    return Err(AppError::new("server.sandboxes_need_a_domain"));
                }
                (None, _) => None,
            };
            // Read before anything is served, so a wrong name is said at the
            // terminal; kept where the operator's commands read it too.
            // Plans replace the free list (spec 145). A sign-up with plans on
            // does not need that list: it starts a trial. The hosted server
            // stays closed until XLARGE_SIGN_UP_TERMS is set.
            let plans_on = workspace::plans_or_free(plans.as_deref(), free_modules.as_deref())?;
            xlarge_platform::plan::enable(plans_on);
            if let Some(text) = given(trial_days.clone()) {
                match text.trim().parse::<u32>() {
                    Ok(0) => {}
                    Ok(days) => xlarge_platform::plan::set_trial_days(days),
                    Err(_) => {
                        return Err(AppError::new("server.bad_trial_days").with("given", text));
                    }
                }
            }
            let free = if plans_on {
                None
            } else {
                workspace::free_list(&modules::manifests()?, free_modules.as_deref())?
            };
            // Sign-ups only where a workspace has an address of its own, some
            // modules are free and the person can read what they accept.
            let sign_up = match given(sign_up_terms) {
                None => None,
                Some(terms) => {
                    if !matches!(served, workspaces::Served::ByHost { .. }) {
                        return Err(AppError::new("server.sign_up_needs_a_domain"));
                    }
                    if free.is_none() && !plans_on {
                        return Err(AppError::new("server.sign_up_needs_free_modules"));
                    }
                    let legal = legal
                        .clone()
                        .filter(|url| {
                            url.trim().starts_with("https://") || url.trim().starts_with("http://")
                        })
                        .ok_or_else(|| AppError::new("server.sign_up_needs_legal"))?;
                    let per_day = given(sign_ups_per_day)
                        .map(|text| {
                            text.trim()
                                .parse::<i64>()
                                .ok()
                                .filter(|n| *n >= 0)
                                .ok_or_else(|| {
                                    AppError::new("server.bad_sign_ups_per_day").with("given", text)
                                })
                        })
                        .transpose()?
                        .unwrap_or(xlarge_platform::sign_up::PER_DAY);
                    tracing::info!(
                        terms,
                        per_day,
                        "this server takes sign-ups at its bare domain"
                    );
                    let signup = sign_up::SignUp::new(terms, legal, per_day).with_plans(plans_on);
                    #[cfg(debug_assertions)]
                    let signup = if std::env::var_os("XLARGE_WALK_MAIL_DNS").is_some() {
                        signup.with_mail_lookup(std::sync::Arc::new(|_| Box::pin(async { true })))
                    } else {
                        signup
                    };
                    Some(signup)
                }
            };
            let db = connect(&settings).await?;
            // The platform's tables first: the list has one of its own.
            tenant::migrate(&db).await?;
            if plans_on {
                // A leftover free list would disagree with the plan. Workspaces
                // that have no plan keep every module they already use.
                entitlement::keep_free(&db, None).await?;
                let marked = xlarge_platform::plan::grandfather_missing(&db).await?;
                tracing::info!(marked, "workspaces with no plan keep what they use");
            } else {
                entitlement::keep_free(&db, free.as_deref()).await?;
                if let Some(free) = &free {
                    tracing::info!(?free, "the modules this service gives for nothing");
                }
            }
            // After grandfathering, so a plan written just above is copied.
            // A billing row that is already there is left alone.
            let billed = workspace::migrate_billing(&db).await?;
            if billed > 0 {
                tracing::info!(billed, "workspaces billed from the plan they had");
            }
            // A fresh hosted database gets the default list. One that already
            // has a draft or a published list is left alone. The browser walk
            // is not the hosted service (plans stay off, so the throwaway
            // workspace keeps its modules). `XLARGE_WALK_PRICES` publishes
            // the same opening list on a development build, so the site's
            // pricing page can read it. A release build ignores it.
            let walk_prices =
                cfg!(debug_assertions) && std::env::var_os("XLARGE_WALK_PRICES").is_some();
            let seeded = workspace::seed_prices(&db, plans_on || walk_prices).await?;
            if seeded {
                tracing::info!("published the opening price list");
            }
            // The walk pays a month against the in-process fake (spec 171).
            // A release build ignores the variable.
            install_walk_payments()?;
            match &served {
                workspaces::Served::One(id) => {
                    let record = wait_for_the_workspace(
                        || resolve_served_tenant(&db, id),
                        || store.maintenance(),
                        LOOK_AGAIN_AFTER,
                    )
                    .await?;
                    tracing::info!(tenant = record.key, state = record.state, "serving");
                    // Schema is applied as the server; every request afterwards
                    // is answered as the workspace's own user (`Db::tenant`).
                    let handle = db.tenant_as_server(id).await?;
                    bring_up_to_date(&handle).await?;
                    xlarge_platform::company_partner::at_startup(&handle, &record.name).await?;
                    // An existing workspace with no country moves onto
                    // Turkiye, and the package loads in that same pass. The
                    // mark stays in the platform and still does not rename a
                    // book (spec 186).
                    mark_existing_and_load(&db, &handle, &record.key).await?;
                    // What its kind wanted that this build is the first to
                    // carry (spec 081).
                    workspace::arrivals(&db, &handle, &record.key).await?;
                    // The walk's subscription screen, and only that server.
                    if walk_prices {
                        workspace::plant_walk_billing(&db, &record.key).await?;
                    }
                }
                workspaces::Served::ByHost { domain } => {
                    // Every workspace that may be asked for, brought up to this
                    // build before the first request arrives. One made later
                    // is made by a command of this build, which does the same.
                    tenant::migrate(&db).await?;
                    let mut served = 0;
                    for record in tenant::list(&db).await? {
                        if record.demo_pending != Some(true) && record.state()?.serves_requests() {
                            let handle = db.tenant_as_server(&record.id()?).await?;
                            bring_up_to_date(&handle).await?;
                            xlarge_platform::company_partner::at_startup(&handle, &record.name)
                                .await?;
                            mark_existing_and_load(&db, &handle, &record.key).await?;
                            workspace::arrivals(&db, &handle, &record.key).await?;
                            served += 1;
                        }
                    }
                    tracing::info!(
                        domain = domain.as_str(),
                        workspaces = served,
                        "serving every workspace under this domain"
                    );
                }
            }
            serve(
                db,
                store,
                served,
                demo,
                sign_up,
                demo::notice_of(legal),
                site_domain,
                listen,
                port,
                web,
                client_header,
                company,
            )
            .await
        }
        Command::Admin(Admin::DemoWorkspace {
            tenant,
            owner,
            kind,
        }) => {
            let db = connect(&settings).await?;
            let key = TenantId::parse(tenant)?;
            let kind = kind.unwrap_or_else(|| demo::FRONT_DOOR.to_string());
            let handle = demo::kept(&db, &store, &key, &owner, &kind).await?;
            let grant = identity::issue_agent_session(&handle, &owner).await?;
            note_in_the_chain(
                &handle,
                key.as_str(),
                "identity.issue_agent_token",
                serde_json::json!({ "account": grant.user.id, "expiresAt": grant.expires_at }),
            )
            .await?;
            // Shown once, because the server keeps only a digest of it.
            println!("{}", grant.token);
            eprintln!(
                "an agent may now act for {} in {} until {}. Every change it makes \
                 is recorded as theirs.",
                grant.user.email,
                key.as_str(),
                grant.expires_at
            );
            Ok(())
        }
        Command::Admin(Admin::Post { tenant }) => {
            let db = connect(&settings).await?;
            let (ctx, registry) = as_the_machine(&db, &store, &tenant).await?;
            let ran = registry
                .call(&ctx, "accounting.post", serde_json::json!({}))
                .await?;
            println!(
                "{} posted, {} reversed, {} waiting on a closed month, {} refused",
                ran["posted"],
                ran["reversed"],
                ran["waiting"],
                ran["refused"].as_array().map_or(0, Vec::len)
            );
            for refused in ran["refused"].as_array().into_iter().flatten() {
                println!(
                    "  {} {}: {} ({})",
                    refused["document"].as_str().unwrap_or_default(),
                    refused["reference"].as_str().unwrap_or_default(),
                    refused["code"].as_str().unwrap_or_default(),
                    refused["account"].as_str().unwrap_or_default()
                );
            }
            Ok(())
        }
        Command::Admin(Admin::Audit { tenant }) => {
            let db = connect(&settings).await?;
            audit_command(&db, &tenant).await
        }
        Command::Admin(Admin::Demo(command)) => {
            let db = connect(&settings).await?;
            tenant::migrate(&db).await?;
            match command {
                DemoCommand::Leads => {
                    let (kept, news) = xlarge_platform::leads::counted(&db).await?;
                    println!("{kept} address(es) kept, {news} of them asked for news");
                }
                DemoCommand::Forget { email } => {
                    let gone = xlarge_platform::leads::forget(&db, &email).await?;
                    println!("{gone} address(es) removed");
                }
            }
            Ok(())
        }
        Command::Admin(Admin::Entitlement(command)) => {
            let db = connect(&settings).await?;
            tenant::migrate(&db).await?;
            match command {
                EntitlementCommand::List { tenant } => {
                    for row in entitlement::list(&db, &tenant).await? {
                        println!(
                            "{:<16} {:<8} {}",
                            row.module,
                            if row.is_live() { "live" } else { "off" },
                            row.note.unwrap_or_default()
                        );
                    }
                    Ok(())
                }
                EntitlementCommand::Grant {
                    tenant,
                    module,
                    note,
                } => {
                    if workspace::has_a_plan(&db, &tenant).await? {
                        return Err(AppError::forbidden("workspace.plan_decides"));
                    }
                    // The workspace is opened **first**, and the order is the
                    // whole of this. It used to write the grant row and then
                    // open the workspace, so a command naming a workspace that
                    // does not exist — or one that is prospect, suspended,
                    // exported or deleted — exited non-zero having already
                    // written the row: the grant stood, nothing was enabled,
                    // and running the command again after fixing the state said
                    // "already granted" and enabled nothing either. Half of a
                    // two-step left behind by a command that reported failure.
                    // Opened as the workspace, which is what refuses a key
                    // that is not there or not open for business; the handle
                    // itself is not what the tables are made with.
                    tenant_handle(&db, &tenant).await?;
                    dependencies_are_granted(&db, &tenant, &module).await?;
                    // A module's schema is the server's work, not a workspace
                    // user's: a schema file may carry a `DEFINE SEQUENCE`,
                    // which a workspace's own EDITOR is refused (ADR 0023,
                    // measured). This path was left behind when provisioning
                    // and restoring were moved, and a grant on a module whose
                    // schema had moved then failed for ever, having already
                    // written the row.
                    let handle = db
                        .tenant_as_server(&TenantId::parse(tenant.clone())?)
                        .await?;
                    // The tables first, the row second. The row says a
                    // workspace may use the module; the tables are what there
                    // is to use, and a row standing in front of tables that
                    // were never made is the half a failed command used to
                    // leave behind.
                    let enabled = modules::enable(&handle, &module).await?;
                    let row = entitlement::grant(&db, &tenant, &module, note, None).await?;
                    if enabled {
                        println!("{} may use {}", row.tenant, row.module);
                    } else {
                        println!(
                            "{} may use {}, but this build carries no module by that name",
                            row.tenant, row.module
                        );
                    }
                    Ok(())
                }
                EntitlementCommand::Revoke { tenant, module } => {
                    if workspace::has_a_plan(&db, &tenant).await? {
                        return Err(AppError::forbidden("workspace.plan_decides"));
                    }
                    nothing_granted_needs(&db, &tenant, &module).await?;
                    entitlement::revoke(&db, &tenant, &module).await?;
                    println!("{tenant} may no longer use {module}");
                    Ok(())
                }
            }
        }
        Command::Admin(Admin::Jobs(command)) => {
            let db = connect(&settings).await?;
            match command {
                JobsCommand::List { tenant } => {
                    let handle = tenant_handle(&db, &tenant).await?;
                    for job in jobs::list(&handle).await? {
                        println!(
                            "{:<20} {:<8} {:<26} runs {:<5} failures {:<5} {}",
                            job.key,
                            job.schedule,
                            job.next_run_at
                                .map(|at| at.to_rfc3339())
                                .unwrap_or_else(|| "-".into()),
                            job.runs,
                            job.failures,
                            job.last_error.unwrap_or_default()
                        );
                    }
                    Ok(())
                }
                JobsCommand::Run { tenant, key } => {
                    let handle = tenant_handle(&db, &tenant).await?;
                    let job = jobs::run_now(&handle, &key).await?;
                    println!("{} will run at the next pass", job.key);
                    Ok(())
                }
            }
        }
        Command::Admin(Admin::Actions) => {
            // The same declarations the API document, the agent's tool list and
            // every button are built from. If this disagrees with what the
            // product does, the product is what is wrong.
            for def in modules::registry()?.iter() {
                println!(
                    "{:<22} {:<18} {:<6} {:<8} {}",
                    def.name,
                    def.permission,
                    format!("{:?}", def.kind).to_lowercase(),
                    if def.confirm { "confirm" } else { "" },
                    def.summary
                );
            }
            Ok(())
        }
        // Answered above, before anything was read.
        Command::Health { port } => health(port),
        Command::Mcp { tenant, token } => {
            let db = connect(&settings).await?;
            let id = TenantId::parse(tenant)?;
            let record = resolve_served_tenant(&db, &id).await?;
            tracing::info!(tenant = record.key, "an agent is connecting");
            mcp::serve(db, store, id, modules::registry()?, token).await
        }
        Command::Admin(Admin::Words(command)) => words_command(command),
        Command::Admin(Admin::Modules) => {
            for manifest in modules::manifests()? {
                println!(
                    "{:<12} {:<10} schema v{}  {}",
                    manifest.key,
                    format!("{:?}", manifest.edition).to_lowercase(),
                    manifest.schema_version,
                    manifest.name
                );
            }
            Ok(())
        }
        Command::Admin(Admin::Tenant(command)) => {
            let db = connect(&settings).await?;
            tenant_command(&db, &store, command).await
        }
        Command::Admin(Admin::User(command)) => {
            let db = connect(&settings).await?;
            user_command(&db, &store, command).await
        }
        Command::Admin(Admin::Schema {
            action: SchemaAction::Apply { tenant, all },
        }) => {
            let db = connect(&settings).await?;
            schema_command(&db, tenant, all).await.map(|_| ())
        }
    }
}

/// The browser walk's card payments. A development build serves the
/// in-process iyzico fake when `XLARGE_WALK_IYZICO=fake`. A release build
/// ignores the variable, so a hosted service never takes these stand-in keys.
fn install_walk_payments() -> Result<()> {
    if !cfg!(debug_assertions) {
        return Ok(());
    }
    if std::env::var("XLARGE_WALK_IYZICO").ok().as_deref() != Some("fake") {
        return Ok(());
    }
    let fake = xlarge_platform::iyzico::fake::Fake::new("walk-fake", "walk-fake-secret")?;
    xlarge_platform::pay::serve(fake.keys(), false, fake.egress());
    tracing::info!("card payments use the iyzico fake");
    Ok(())
}

#[cfg(test)]
use xlarge_door::restore::Moment;

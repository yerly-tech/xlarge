//! An event, and what its tickets say (spec 111, spec 188), as they cross the
//! wire.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct EventRow {
    pub id: String,
    pub title: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub all_day: bool,
    pub day: String,
    pub last_day: String,
    pub place: Option<String>,
    pub note: Option<String>,
    pub audience: String,
    pub department: Option<String>,
    pub team: Option<String>,
    pub organiser: String,
    pub organiser_email: Option<String>,
    pub state: String,
    pub reason: Option<String>,
    /// The type this event was made from, when it was (spec 190).
    #[serde(default)]
    pub event_type: Option<String>,
    pub coming: i64,
    pub version: i64,
}

/// One answer: who, and whether they are coming.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Answer {
    pub person: String,
    pub email: String,
    pub name: Option<String>,
    pub coming: bool,
    pub at: DateTime<Utc>,
}

/// One event open: its row, who answered, this person's answer, and what may
/// be done with it now.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    #[serde(flatten)]
    pub row: EventRow,
    /// "2026-10-20 09:30 – 11:00", or the day, for the card.
    pub when: String,
    /// The team's or the department's name, where it is for one.
    pub for_whom: Option<String>,
    #[serde(rename = "items")]
    pub answers: Vec<Answer>,
    pub mine: Option<bool>,
    pub planned: bool,
    /// The agenda, earliest first. Empty when the event has no sessions.
    pub sessions: Vec<Session>,
    /// Booth types an exhibitor can rent, and the sponsors on the page.
    pub booths: Vec<BoothType>,
    pub sponsors: Vec<Sponsor>,
    /// Questions the event asks, and the answers stored on its registrations
    /// (spec 190).
    pub questions: Vec<EventQuestion>,
    pub registration_answers: Vec<RegistrationAnswer>,
    /// One booth an exhibitor can book (spec 190).
    pub spots: Vec<BoothSpot>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewEvent {
    pub title: String,
    /// A day and a time where the workspace is, or with its offset.
    #[serde(default)]
    pub starts_at: Option<String>,
    #[serde(default)]
    pub ends_at: Option<String>,
    /// A whole day: `2026-10-20`.
    #[serde(default)]
    pub day: Option<String>,
    #[serde(default)]
    pub place: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub audience: Option<String>,
    #[serde(default)]
    pub department: Option<String>,
    #[serde(default)]
    pub team: Option<String>,
    /// An event type to copy default tickets from (spec 190).
    #[serde(default)]
    pub event_type: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EventChange {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub place: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub note: Option<Option<String>>,
    /// A stage on the board: new, booked, announced, done (spec 190).
    #[serde(default)]
    pub state: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Answering {
    pub id: String,
    /// The event's screen sends it as `mine`, the box that shows this
    /// person's answer.
    #[serde(alias = "mine")]
    pub coming: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Cancelling {
    pub id: String,
    pub version: i64,
    pub reason: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ById {
    pub id: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventFilter {
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub cursor: Option<String>,
}

/// One kind of ticket an event sells: its name, its price in whole kuruş
/// (nought is free), how many seats it has and the moments it sells between.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct TicketType {
    pub id: String,
    pub event: String,
    pub name: String,
    pub price_kurus: i64,
    pub seat_limit: i64,
    pub sale_from: Option<DateTime<Utc>>,
    pub sale_until: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

/// A ticket type being made: the price travels as a whole number of kuruş.
#[derive(Debug, Clone)]
pub struct NewTicketType {
    pub name: String,
    pub price_kurus: i64,
    pub seat_limit: i64,
    pub sale_from: Option<DateTime<Utc>>,
    pub sale_until: Option<DateTime<Utc>>,
}

/// What the organiser sends to make a ticket type. The sale window is two
/// moments in the workspace's zone, the same shape an event's start takes,
/// and either one may be left out.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewTicket {
    pub event: String,
    pub name: String,
    pub price_kurus: i64,
    pub seat_limit: i64,
    #[serde(default)]
    pub sale_from: Option<String>,
    #[serde(default)]
    pub sale_until: Option<String>,
}

/// An event whose tickets or registrations the organiser asks for.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ForEvent {
    pub event: String,
}

/// A registration the organiser cancels.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CancelRegistration {
    pub id: String,
}

/// One person's registration for a ticket type. `state` is `pending_payment`
/// while a paid ticket waits, `confirmed` once it is paid or at once for a
/// free one, `cancelled`, or `checked_in` at the door.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Registration {
    pub id: String,
    pub event: String,
    pub ticket: String,
    pub name: String,
    pub email: String,
    /// The attendee's company, written for the badge. None until then.
    #[serde(default)]
    pub company: Option<String>,
    pub price_kurus: i64,
    pub state: String,
    /// The code the ticket's QR carries: a secret drawn when the person
    /// registers, never an id. NONE only on a row from before the field
    /// existed, which the schema's recompute fills.
    pub ticket_code: Option<String>,
    pub registered_at: DateTime<Utc>,
    pub confirmed_at: Option<DateTime<Utc>>,
    pub cancelled_at: Option<DateTime<Utc>>,
    /// When the door checked this ticket in. None until then.
    #[serde(default)]
    pub checked_in_at: Option<DateTime<Utc>>,
    /// The payment attempt holding a paid seat. None on a free ticket.
    #[serde(default)]
    pub payment: Option<String>,
}

/// What the door answered. `already` is a second scan of a ticket that was
/// checked in before: `when` is that time, as the workspace reads it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckIn {
    pub id: String,
    pub name: String,
    pub state: String,
    pub already: bool,
    pub checked_in_at: DateTime<Utc>,
    /// `2026-11-15 13:04 Europe/Istanbul`, for the line the door shows.
    pub when: String,
}

/// The company an organiser writes on one attendee's badge.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewCompany {
    pub id: String,
    pub company: String,
}

/// One printed badge: the ticket code is first, so the sticker's QR carries it.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Badge {
    pub id: String,
    pub code: String,
    pub name: String,
    pub company: String,
    pub ticket: String,
}

/// The code an organiser scanned or typed at the door.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TicketCode {
    pub code: String,
}

/// One speaker as the public page shows them. `photo` is an http address.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Speaker {
    pub name: String,
    #[serde(default)]
    pub bio: Option<String>,
    #[serde(default)]
    pub photo: Option<String>,
}

/// One session on an event's agenda, as the table keeps it. `quiz` is a
/// course code when this session is that course's quiz, and none otherwise.
/// `cards` are the speakers who have a biography or a photo. A session that
/// only names people keeps those names in `speakers` and an empty `cards`.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct SessionRow {
    pub id: String,
    pub event: String,
    pub title: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub room: Option<String>,
    #[serde(default)]
    pub speakers: Vec<String>,
    /// Speakers who have a biography or a photo, in the same order as `speakers`.
    #[serde(default)]
    pub cards: Vec<Speaker>,
    /// Track tags, in the order the organiser wrote them.
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub quiz: Option<String>,
    /// An address a visitor can open. None when the session has no live link.
    #[serde(default)]
    pub live: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// The same session, with the line the screen and the public page show.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    #[serde(flatten)]
    pub row: SessionRow,
    /// `2026-10-20 09:30 – 10:15 Europe/Istanbul`.
    pub when: String,
    /// The speakers, in one line.
    pub who: String,
    /// The tags, in one line.
    pub tags_line: String,
}

/// What the organiser sends to add a session. The screen about one event
/// sends that event as `id`. Speakers are one name, or several separated by
/// a comma or a new line. `bios` is one biography per speaker: a line that is
/// only `---` separates two. `photos` is one http address per speaker,
/// separated the same way the names are. `tags` are the track's tags.
/// `quiz` is the course code, or empty.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewSession {
    #[serde(alias = "event")]
    pub id: String,
    pub title: String,
    pub starts_at: String,
    pub ends_at: String,
    #[serde(default)]
    pub room: Option<String>,
    #[serde(default)]
    pub speakers: Option<String>,
    #[serde(default)]
    pub bios: Option<String>,
    #[serde(default)]
    pub photos: Option<String>,
    #[serde(default)]
    pub tags: Option<String>,
    #[serde(default)]
    pub quiz: Option<String>,
    /// An address, or empty. Not a broadcast.
    #[serde(default)]
    pub live: Option<String>,
}

/// A kind of booth an event rents out. The price is whole kuruş. `count` is
/// how many of this kind the floor has, not how many are still free.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct BoothType {
    pub id: String,
    pub event: String,
    pub name: String,
    pub price_kurus: i64,
    pub count: i64,
    pub created_at: DateTime<Utc>,
}

/// One booth on the floor (spec 190). The price is the type's, in whole kuruş.
/// `state` is free, reserved or booked.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct BoothSpot {
    pub id: String,
    pub event: String,
    pub booth_type: String,
    pub name: String,
    pub price_kurus: i64,
    pub state: String,
    pub created_at: DateTime<Utc>,
}

/// What the organiser sends to put one named booth of a type on the floor.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewBoothSpot {
    #[serde(alias = "event")]
    pub id: String,
    pub booth_type: String,
    pub name: String,
}

/// A booking of one booth. `state` is pending payment, booked or cancelled.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct BoothBooking {
    pub id: String,
    pub event: String,
    pub booth: String,
    pub name: String,
    pub email: String,
    pub price_kurus: i64,
    pub state: String,
    pub payment: Option<String>,
    /// The card page, filled after checkout. Not stored on the booking.
    #[serde(default)]
    pub page_url: Option<String>,
}

/// What an exhibitor sends to book a booth. A free booth ignores `provider`,
/// `payer` and `callback`. A card payment needs the buyer and the address
/// the provider sends them back to. The buyer's identity number is not
/// printed by [`Debug`].
#[derive(Clone)]
pub struct BookAsk {
    pub name: String,
    pub email: String,
    /// The payment provider, when the booth is not free. Empty on a free one.
    pub provider: String,
    /// The buyer, for a card checkout. None for demo and transfer.
    pub payer: Option<xlarge_module_payment::published::Payer>,
    /// Where the card page sends the buyer back. None when there is no page.
    pub callback: Option<String>,
}

impl std::fmt::Debug for BookAsk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BookAsk")
            .field("name", &self.name)
            .field("email", &self.email)
            .field("provider", &self.provider)
            .field("payer", &self.payer.as_ref().map(|_| "set"))
            .field("callback", &self.callback)
            .finish()
    }
}

/// What the organiser sends. The price and the count arrive as a whole number
/// or as the text a number box holds.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewBooth {
    #[serde(alias = "event")]
    pub id: String,
    pub name: String,
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub price_kurus: i64,
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub count: i64,
}

/// A sponsor shown on the public page: a name, a level, and a logo address
/// when there is one.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Sponsor {
    pub id: String,
    pub event: String,
    pub name: String,
    pub level: String,
    #[serde(default)]
    pub logo: Option<String>,
    /// The public page's text. Empty on a sponsor from before spec 190.
    #[serde(default)]
    pub description: Option<String>,
    /// An http or https address. Empty when the exhibitor named none.
    #[serde(default)]
    pub website: Option<String>,
    /// One booth of this event, when the exhibitor has one.
    #[serde(default)]
    pub booth: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// What the organiser sends to put a description, a website and a booth on
/// one exhibitor. `id` is the event the screen is open on.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExhibitorChange {
    #[serde(alias = "event")]
    pub id: String,
    pub sponsor: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub website: Option<String>,
    #[serde(default)]
    pub booth: Option<String>,
}

/// What the organiser sends. The screen about one event sends that event as `id`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewSponsor {
    #[serde(alias = "event")]
    pub id: String,
    pub name: String,
    pub level: String,
    #[serde(default)]
    pub logo: Option<String>,
}

/// A person registering for a ticket type: who they are, and what they want.
#[derive(Debug, Clone)]
pub struct Registering {
    pub ticket: String,
    pub name: String,
    pub email: String,
}

/// One answer sent with a registration. `attendee` is empty when the question
/// is asked once for the registration, and the person's name when it is asked
/// of each attendee. A text question sends `text`; one choice sends `choice`;
/// several send `choices`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GivenAnswer {
    pub question: String,
    #[serde(default)]
    pub attendee: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub choice: Option<String>,
    #[serde(default)]
    pub choices: Vec<String>,
}

/// A question on an event, as the table keeps it.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct QuestionRow {
    pub id: String,
    pub event: String,
    pub prompt: String,
    pub kind: String,
    pub scope: String,
    #[serde(default)]
    pub choices: Vec<String>,
    pub created_at: DateTime<Utc>,
}

/// The same question, with the choices on one line for the screen.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventQuestion {
    #[serde(flatten)]
    pub row: QuestionRow,
    pub choices_line: String,
}

/// What the organiser sends to add a question. The screen about one event
/// sends that event as `id`. Choices are one line, or several separated by a
/// comma or a new line.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewQuestion {
    #[serde(alias = "event")]
    pub id: String,
    pub prompt: String,
    pub kind: String,
    pub scope: String,
    #[serde(default)]
    pub choices: Option<String>,
}

/// One stored answer, as the event's screen and its export list it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistrationAnswer {
    pub registration: String,
    pub name: String,
    pub email: String,
    pub scope: String,
    pub attendee: String,
    pub prompt: String,
    pub kind: String,
    pub answer: String,
}

/// An event type (spec 190): a name and the seats a default ticket takes.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct EventType {
    pub id: String,
    pub name: String,
    pub seat_limit: i64,
    pub created_at: DateTime<Utc>,
}

/// What the organiser sends to make a type.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewType {
    pub name: String,
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub seat_limit: i64,
}

/// A default ticket on a type.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct TypeTicket {
    pub id: String,
    pub event_type: String,
    pub name: String,
    pub price_kurus: i64,
    pub seat_limit: i64,
    pub created_at: DateTime<Utc>,
}

/// What the organiser sends to add a default ticket.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewTypeTicket {
    pub event_type: String,
    pub name: String,
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub price_kurus: i64,
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub seat_limit: i64,
}

/// A default question on a type.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct TypeQuestion {
    pub id: String,
    pub event_type: String,
    pub prompt: String,
    pub kind: String,
    pub scope: String,
    #[serde(default)]
    pub choices: Vec<String>,
    pub created_at: DateTime<Utc>,
}

/// What the organiser sends. Choices are one line, or several separated by
/// a comma or a new line.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewTypeQuestion {
    pub event_type: String,
    pub prompt: String,
    pub kind: String,
    pub scope: String,
    #[serde(default)]
    pub choices: Option<String>,
}

/// A default mail on a type.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct TypeMail {
    pub id: String,
    pub event_type: String,
    pub moment: String,
    pub offset_n: i64,
    pub offset_unit: String,
    pub template: String,
    pub created_at: DateTime<Utc>,
}

/// What the organiser sends. `moment` is after_registration, before_event
/// or after_event.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewTypeMail {
    pub event_type: String,
    pub moment: String,
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub offset_n: i64,
    pub offset_unit: String,
    pub template: String,
}

/// A mail schedule on an event (spec 190). `moment` is after registration,
/// before the event or after it. `template` is a mail_templates id.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct EventMail {
    pub id: String,
    pub event: String,
    pub moment: String,
    pub offset_n: i64,
    pub offset_unit: String,
    pub template: String,
    pub created_at: DateTime<Utc>,
}

/// What the organiser sends to schedule a mail on an event.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewEventMail {
    #[serde(alias = "event")]
    pub id: String,
    pub moment: String,
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub offset_n: i64,
    pub offset_unit: String,
    pub template: String,
}

/// How many mails one pass queued. A second pass is nought: each registration
/// and schedule is sent once.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MailsSent {
    pub queued: i64,
}

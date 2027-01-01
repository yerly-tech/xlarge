//! An event as a visitor reads it: the agenda, sponsors, booths and the
//! ticket form, and the pass a visitor opens with their code.

use maud::{PreEscaped, html};

use super::shared::{frame, word};

/// One ticket a visitor can take on the event page.
#[derive(Clone, Debug)]
pub struct EventOffer {
    pub id: String,
    pub name: String,
    pub price_kurus: i64,
}

/// One line of the public agenda. `when` is already in the workspace's zone.
/// `quiz` is a course code: the page links `/learn/<quiz>` and does not
/// copy the quiz.
/// One speaker on the public agenda, when they have a biography or a photo.
pub struct AgendaSpeaker {
    pub name: String,
    pub bio: Option<String>,
    pub photo: Option<String>,
}

/// One question of a session's quiz, without the correct choice.
#[derive(Clone, Debug)]
pub struct AgendaQuestion {
    pub prompt: String,
    pub choices: Vec<String>,
}

pub struct AgendaLine {
    pub id: String,
    pub title: String,
    pub when: String,
    pub room: Option<String>,
    pub speakers: String,
    pub cards: Vec<AgendaSpeaker>,
    pub tags: Vec<String>,
    pub quiz: Option<String>,
    /// Shown only once the session has ended (`quiz_open`).
    pub questions: Vec<AgendaQuestion>,
    pub attendance: i64,
    pub quiz_open: bool,
    /// An address. A link when it is http. An embedded frame only while the
    /// session is on (`live_now`). This product does not broadcast.
    pub live: Option<String>,
    /// The session is on, and `live` is an http address.
    pub live_now: bool,
}

/// A sponsor on the public page. `logo` is an address, drawn as an image.
pub struct SponsorLine {
    pub name: String,
    pub level: String,
    pub logo: Option<String>,
}

/// A booth type on the public page. The price is whole minor units
/// of the page's currency.
pub struct BoothLine {
    pub name: String,
    pub price_kurus: i64,
    pub count: i64,
}

/// The event's public page. No withdrawal, distance-sales or preliminary
/// text is drawn: that question is still with the lawyer (spec 188).
pub struct EventTickets {
    pub id: String,
    pub title: String,
    pub place: Option<String>,
    pub offers: Vec<EventOffer>,
    pub providers: Vec<&'static str>,
    pub agenda: Vec<AgendaLine>,
    pub sponsors: Vec<SponsorLine>,
    pub booths: Vec<BoothLine>,
    pub tender: crate::tender::Tender,
    pub notice: Option<String>,
    pub ticket_href: Option<String>,
    pub page_url: Option<String>,
    pub waiting: bool,
    pub pending: bool,
}

/// The event page. The form posts back to `/events/<id>`.
pub fn event_tickets(theme: &str, language: &str, page: &EventTickets) -> String {
    let action = format!("/events/{}", page.id);
    frame(
        theme,
        language,
        &page.title,
        None,
        None,
        html! {
            h1 { (page.title) }
            @if let Some(place) = &page.place {
                p { (place) }
            }
            @if !page.agenda.is_empty() {
                h2 { (word(language, "website.event.agenda")) }
                ul {
                    @for line in &page.agenda {
                        li {
                            (line.title)
                            " "
                            (line.when)
                            @if let Some(room) = &line.room {
                                " "
                                (room)
                            }
                            @if !line.speakers.is_empty() {
                                " "
                                (line.speakers)
                            }
                            @for card in &line.cards {
                                p {
                                    @if let Some(photo) = card.photo.as_deref().filter(|photo| live_link(photo)) {
                                        img src=(photo) alt=(card.name);
                                        " "
                                    }
                                    (card.name)
                                    @if let Some(bio) = &card.bio {
                                        " "
                                        (bio)
                                    }
                                }
                            }
                            @if !line.tags.is_empty() {
                                p {
                                    (word(language, "website.event.tags"))
                                    " "
                                    (line.tags.join(", "))
                                }
                            }
                            @if line.quiz_open && !line.questions.is_empty() {
                                @for question in &line.questions {
                                    p { (question.prompt) }
                                    ul {
                                        @for choice in &question.choices {
                                            li { (choice) }
                                        }
                                    }
                                }
                                p {
                                    (word(language, "website.event.attendance"))
                                    " "
                                    (line.attendance)
                                }
                                form method="post" action=(action) {
                                    input type="hidden" name="quizSession" value=(line.id);
                                    p {
                                        label {
                                            (word(language, "website.event.name"))
                                            " "
                                            input type="text" name="name" maxlength="120";
                                        }
                                    }
                                    p {
                                        label {
                                            (word(language, "website.event.email"))
                                            " "
                                            input type="email" name="email" maxlength="200";
                                        }
                                    }
                                    p {
                                        button type="submit" { (word(language, "website.event.count_me")) }
                                    }
                                }
                            }
                            @if let Some(quiz) = &line.quiz {
                                " "
                                a href=(format!("/learn/{quiz}")) {
                                    (word(language, "website.event.quiz"))
                                }
                            }
                            @if line.live_now {
                                @if let Some(live) = &line.live {
                                    p {
                                        (word(language, "website.event.live_now"))
                                    }
                                    iframe title=(word(language, "website.event.live_now")) src=(live) {}
                                }
                            }
                            @if let Some(live) = &line.live {
                                " "
                                @if live_link(live) {
                                    a href=(live) { (word(language, "website.event.live")) }
                                } @else {
                                    (live)
                                }
                            }
                        }
                    }
                }
            }
            @if !page.sponsors.is_empty() {
                h2 { (word(language, "website.event.sponsors")) }
                ul {
                    @for sponsor in &page.sponsors {
                        li {
                            @if let Some(logo) = &sponsor.logo {
                                img src=(logo) alt=(sponsor.name);
                                " "
                            }
                            (sponsor.name)
                            " "
                            (sponsor.level)
                        }
                    }
                }
            }
            @if !page.booths.is_empty() {
                h2 { (word(language, "website.event.booths")) }
                ul {
                    @for booth in &page.booths {
                        li {
                            (booth.name)
                            " "
                            (page.tender.text(booth.price_kurus))
                            " "
                            (booth.count)
                        }
                    }
                }
            }
            @if let Some(notice) = &page.notice {
                p { (word(language, notice)) }
            }
            @if page.waiting {
                p { (word(language, "website.event.waiting")) }
            }
            @if page.pending {
                p { (word(language, "website.event.pending")) }
            }
            @if let Some(href) = &page.ticket_href {
                p {
                    (word(language, "website.event.confirmed"))
                    " "
                    a href=(href) { (word(language, "website.event.see")) }
                }
            }
            @if page.providers.is_empty() && page.offers.iter().any(|o| o.price_kurus > 0) {
                p { (word(language, "website.event.no_payment")) }
            }
            @if page.offers.is_empty() {
                p { (word(language, "website.event.closed")) }
            } @else if !page.providers.is_empty() || page.offers.iter().any(|o| o.price_kurus == 0) {
                form method="post" action=(action) {
                    p {
                        label {
                            (word(language, "website.event.name"))
                            " "
                            input type="text" name="name";
                        }
                    }
                    p {
                        label {
                            (word(language, "website.event.email"))
                            " "
                            input type="email" name="email";
                        }
                    }
                    p {
                        label {
                            (word(language, "website.event.ticket"))
                            " "
                            select name="ticket" {
                                @for offer in &page.offers {
                                    option value=(offer.id) disabled[offer.price_kurus > 0 && page.providers.is_empty()] {
                                        (offer.name)
                                        " "
                                        @if offer.price_kurus == 0 {
                                            (word(language, "website.event.free"))
                                        } @else {
                                            (page.tender.text(offer.price_kurus))
                                        }
                                    }
                                }
                            }
                        }
                    }
                    @if !page.providers.is_empty() {
                        p {
                            select name="provider" {
                                @for kind in &page.providers {
                                    option value=(kind) { "Demo" }
                                }
                            }
                        }
                    }
                    p { button type="submit" { (word(language, "website.event.register")) } }
                }
                @if let Some(url) = &page.page_url {
                    p { a href=(url) { (word(language, "website.event.pay")) } }
                }
            }
        },
    )
}

/// The ticket the visitor opens with their code. The QR is the code.
pub fn event_pass(theme: &str, language: &str, pass: &crate::tickets::Pass) -> String {
    frame(
        theme,
        language,
        &pass.title,
        None,
        None,
        html! {
            h1 { (pass.title) }
            p { (pass.holder) }
            p { (pass.ticket_name) }
            @if let Some(qr) = &pass.qr {
                (PreEscaped(qr.as_str()))
                @if pass.refund.is_some_and(|r|r.partial && !r.taken) {
                    p { (word(language, "website.event.part_kept")) }
                } @else if pass.refund.is_some_and(|r|!r.taken) {
                    p { (word(language, "website.event.ticket_kept")) }
                }
            } @else if pass.refund.is_some_and(|r|r.partial && r.taken) {
                p { (word(language, "website.event.part_returned")) }
            } @else if pass.refund.is_some_and(|r|r.taken) {
                p { (word(language, "website.event.ticket_refunded")) }
            } @else if pass.cancelled {
                p { (word(language, "website.event.ticket_cancelled")) }
            } @else {
                p { (word(language, "website.event.not_ready")) }
            }
        },
    )
}

/// A live field is a link when it is an http address. The page embeds it
/// only while the session is on.
pub(crate) fn live_link(live: &str) -> bool {
    let live = live.to_ascii_lowercase();
    live.starts_with("https://") || live.starts_with("http://")
}

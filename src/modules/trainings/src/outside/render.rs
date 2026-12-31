//! The public pages drawn as HTML.

use super::{Asked, CertificateShown, CourseShown, PAYER_FIELDS, Quiz, Shown, escape, money, word};

/// The catalogue page, or one course. The notice is an error code, drawn as words.
pub fn html(language: &str, shown: &Shown, notice: Option<&str>, page_url: Option<&str>) -> String {
    let title = escape(&word(language, "trainings.outside.title"));
    let mut body = format!(
        "<!DOCTYPE html><html lang=\"{language}\"><head><meta charset=\"utf-8\"><title>{title}</title></head><body><h1>{title}</h1>"
    );
    if let Some(code) = notice {
        let text = escape(&word(language, code));
        body.push_str(&format!("<p>{text}</p>"));
    }
    if let Some(url) = page_url {
        let url = escape(url);
        body.push_str(&format!("<p><a href=\"{url}\">{url}</a></p>"));
    }
    if let Some(asked) = &shown.asked {
        body.push_str(&code_form(language, asked));
    }
    body.push_str("<ul>");
    for course in &shown.courses {
        let href = escape(&format!("/learn/{}", course.code));
        let name = escape(&course.title);
        let price = match course.price_kurus {
            Some(kurus) => escape(&money(kurus, &shown.currency, shown.places)),
            None => escape(&word(language, "trainings.outside.free")),
        };
        body.push_str(&format!("<li><a href=\"{href}\">{name}</a> {price}</li>"));
    }
    body.push_str("</ul>");
    if let Some(course) = &shown.course {
        body.push_str(&course_html(language, course));
    }
    body.push_str("</body></html>");
    body
}

/// The form for the code that was mailed. It carries what was typed, so the
/// code is checked against that address.
fn code_form(language: &str, asked: &Asked) -> String {
    format!(
        "<form method=\"post\"><input type=\"hidden\" name=\"email\" value=\"{}\"><input type=\"hidden\" name=\"name\" value=\"{}\"><label>{} <input name=\"one_time_code\" inputmode=\"numeric\" autocomplete=\"one-time-code\" required></label><button>{}</button></form>",
        escape(&asked.email),
        escape(asked.name.as_deref().unwrap_or_default()),
        escape(&word(language, "trainings.outside.code_label")),
        escape(&word(language, "trainings.outside.code_confirm")),
    )
}

fn course_html(language: &str, course: &CourseShown) -> String {
    let mut body = format!(
        "<h2>{}</h2><p>{}</p>",
        escape(&course.title),
        escape(&course.summary)
    );
    if let Some(refund) = course.refund {
        let code = match (refund.partial, refund.taken) {
            (true, true) => "trainings.outside.part_returned",
            (true, false) => "trainings.outside.part_kept",
            (false, true) => "trainings.outside.refunded",
            (false, false) => "trainings.outside.kept",
        };
        body.push_str(&format!("<p>{}</p>", escape(&word(language, code))));
    }
    if !course.admitted {
        if course.signed_in && course.price_kurus.is_none() {
            let join = escape(&word(language, "trainings.outside.join"));
            let href = escape(&format!("/learn/{}", course.code));
            body.push_str(&format!(
                "<form method=\"post\" action=\"{href}\"><button>{join}</button></form>"
            ));
        } else {
            let label = escape(&word(language, "trainings.outside.email_label"));
            let name_label = escape(&word(language, "trainings.outside.certificate.name"));
            let sign = escape(&word(language, "trainings.outside.sign"));
            body.push_str(&format!(
                "<form method=\"post\"><label>{name_label} <input name=\"name\" autocomplete=\"name\"></label><label>{label} <input name=\"email\" type=\"email\"></label><button>{sign}</button></form>"
            ));
        }
    }
    if course.price_kurus.is_some() && !course.admitted {
        body.push_str(&pay_form(language, course));
    }
    if course.admitted {
        let heading = escape(&word(language, "trainings.outside.lessons"));
        body.push_str(&format!("<h3>{heading}</h3><ul>"));
        for lesson in &course.lessons {
            let name = escape(&lesson.title);
            if lesson.done {
                body.push_str(&format!("<li>{name}</li>"));
            } else {
                let done = escape(&word(language, "trainings.outside.done"));
                let id = escape(&lesson.id);
                body.push_str(&format!(
                    "<li>{name} <form method=\"post\"><input type=\"hidden\" name=\"lesson\" value=\"{id}\"><button>{done}</button></form></li>"
                ));
            }
        }
        body.push_str("</ul>");
        if let Some(quiz) = &course.quiz {
            body.push_str(&quiz_html(language, quiz));
        }
    }
    body
}

fn quiz_html(language: &str, quiz: &Quiz) -> String {
    let heading = escape(&word(language, "trainings.outside.quiz"));
    if let Some(score) = quiz.score {
        let line = if quiz.passed {
            word(language, "trainings.outside.quiz_passed")
        } else {
            word(language, "trainings.outside.quiz_failed")
        };
        let line = line
            .replace("{score}", &score.to_string())
            .replace("{pass}", &quiz.pass_mark.to_string());
        let mut body = format!("<h3>{heading}</h3><p>{}</p>", escape(&line));
        if let Some(code) = &quiz.certificate {
            let view = escape(&format!("/verify/{code}"));
            let download = escape(&format!("/certificate/{code}"));
            body.push_str(&format!(
                "<p><a href=\"{view}\">{}</a> <a href=\"{download}\">{}</a></p>",
                escape(&word(language, "trainings.outside.certificate.view")),
                escape(&word(language, "trainings.outside.certificate.download")),
            ));
        }
        return body;
    }
    if quiz.questions.is_empty() {
        return String::new();
    }
    let mut body = format!(
        "<h3>{heading}</h3><p>{}</p><form method=\"post\"><input type=\"hidden\" name=\"quiz\" value=\"1\">",
        escape(&word(language, "trainings.outside.quiz_intro")),
    );
    if !quiz.named {
        body.push_str(&format!(
            "<label>{} <input name=\"name\" autocomplete=\"name\"></label>",
            escape(&word(language, "trainings.outside.certificate.name")),
        ));
    }
    for (index, question) in quiz.questions.iter().enumerate() {
        body.push_str(&format!("<p>{}</p>", escape(&question.prompt)));
        for (choice, text) in question.choices.iter().enumerate() {
            body.push_str(&format!(
                "<label><input type=\"radio\" name=\"q{index}\" value=\"{choice}\" required> {}</label>",
                escape(text),
            ));
        }
    }
    let send = escape(&word(language, "trainings.outside.quiz_send"));
    body.push_str(&format!(
        "<p><button type=\"submit\">{send}</button></p></form>"
    ));
    body
}

/// The public page a verification code opens: the name, the course and the
/// day, and a link to the file. Nothing else about the learner is here.
pub fn verify_html(language: &str, view: Option<&CertificateShown>) -> String {
    let title = escape(&word(language, "trainings.outside.certificate.title"));
    let mut body = format!(
        "<!DOCTYPE html><html lang=\"{language}\"><head><meta charset=\"utf-8\"><title>{title}</title></head><body><h1>{title}</h1>"
    );
    match view {
        Some(view) => {
            let download = escape(&format!("/certificate/{}", view.code));
            body.push_str(&format!(
                "<dl><dt>{}</dt><dd>{}</dd><dt>{}</dt><dd>{}</dd><dt>{}</dt><dd>{}</dd></dl><p><a href=\"{download}\">{}</a></p>",
                escape(&word(language, "trainings.outside.certificate.name")),
                escape(&view.name),
                escape(&word(language, "trainings.outside.certificate.course")),
                escape(&view.course),
                escape(&word(language, "trainings.outside.certificate.date")),
                escape(&view.date),
                escape(&word(language, "trainings.outside.certificate.download")),
            ));
        }
        None => body.push_str(&format!(
            "<p>{}</p>",
            escape(&word(language, "trainings.outside.certificate.unknown"))
        )),
    }
    body.push_str("</body></html>");
    body
}

fn pay_form(language: &str, course: &CourseShown) -> String {
    let price = course
        .price_kurus
        .map(|kurus| money(kurus, &course.currency, course.places))
        .unwrap_or_default();
    let mut body = format!(
        "<form method=\"post\"><p>{}</p><label>{} <select name=\"provider\"><option value=\"demo\">{}</option><option value=\"transfer\">{}</option><option value=\"iyzico\">{}</option></select></label>",
        escape(&price),
        escape(&word(language, "trainings.outside.provider")),
        escape(&word(language, "trainings.outside.demo")),
        escape(&word(language, "trainings.outside.transfer")),
        escape(&word(language, "trainings.outside.iyzico")),
    );
    for (name, key) in PAYER_FIELDS {
        let label = escape(&word(language, key));
        body.push_str(&format!("<label>{label} <input name=\"{name}\"></label>"));
    }
    let pay = escape(&word(language, "trainings.outside.pay"));
    body.push_str(&format!("<button>{pay}</button></form>"));
    body
}

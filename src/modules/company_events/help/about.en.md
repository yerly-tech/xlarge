+++
id = "company_events.about"
module = "company_events"
lang = "en"
title = "Events: the company's events and who is coming"
screens = ["company_events.list", "company_events.event", "company_events.door", "company_events.types", "company_events.badges", "company_events.badge"]
asks = ["plan a team meeting", "say I am coming", "cancel an event", "make an event type"]
+++
An **event** is something the company holds: a meeting, a briefing, a day off together. It is for everybody, a team or a department, and people say whether they are coming.

## How to do it
1. Open **Events** in the **Organisation** group and press **New event**. Give it a **Title**, when it **Starts** and **Ends**, **Where** and who it is **For**, and press **New event**.
2. On the event's screen, tick **I am coming** or leave it unticked, and press **Save my answer**. You can change your answer while it is open (new, booked or announced).
3. Whoever organised it, or a manager, presses **Cancel the event** and gives a **Reason**: those coming are told.
4. The events list is a board: new, booked, announced, done, cancelled. Drag an event, or change its **State** on the card. Once it has happened, mark it done.
5. At the door, open **Door**, scan the code on the ticket or type it, and press **Check in**. The first scan checks that person in. A second scan says when they were already checked in. A cancelled ticket, or one that is not paid, is refused.
6. On the event, while it is open, press **Add a session**. Give it a **Title**, when it **Starts** and **Ends**, a **Room**, the **Speakers** (one name, or several separated by commas), **Biographies** (one for each speaker; a line that is only --- separates two), **Photos** (one http address for each speaker) and **Tags**. When a course's quiz belongs to it, give that course's **Quiz** code. A **Live link** is an address a visitor can open. While the session is on, the public page says it is live now and embeds that address. Nothing is broadcast from here. The public page shows this agenda, each speaker's biography and photo, the tags, and the quiz code links to that course. After the session has ended, the public page shows that course's questions, without the answers, and counts each person once.
7. While it is open, press **Add a booth type** and give a name, a **Price (smallest currency unit)** and **How many**. Press **Add a sponsor** and give a name, a **Level** and, if you have one, a **Logo** address. The public page shows the sponsors and the booths.
8. Open **Event types** to make a template: a name, how many **Seats**, default tickets, questions and mails. A new event can pick that type and receives its default tickets, its questions and its mails. Each mail goes once to a confirmed registration: after they register, a number of hours or days before the event, or after it.
9. While the event is open, press **Add a question**. It is text, one choice or several, asked of each registration or each attendee. A registration stores the answers. **Export answers** downloads them.
10. On the event, press **Badges**. Each confirmed registration is one badge: the person's name, their company, the ticket and a QR of the ticket code. **Print all badges** is one page each. Open one row for that attendee's page, write the **Company** and press **Write the company**, then **Print this badge**.

## Good to know
- An event for a team is answered by its members and its lead; one for a department by the people whose staff card is in it.
- Every event is on the month calendar with the rest of the workspace's dates.
- An event is never deleted, only cancelled.
- Announced events that have not ended are listed on the public site at `/events`, with the date, the place, the seats left and a link to that event's page.
- Each booth is booked on its own at `/events/<id>/booths`. A free one is booked at once. A paid one stays reserved until the payment is done, through the same payment as a ticket. Two bookings cannot hold one booth.
- An exhibitor has a description, a website link and a booth. The public page is `/events/<id>/exhibitors/<sponsor>`, linked from `/events/<id>/exhibitors`.

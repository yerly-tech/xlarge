# trainings

Trainings, certificates and badges (spec 120): the training catalogue; who
completed which training, or holds which certificate that is no training's,
and when it expires, banded due within 30 days and expired and rung to the
person and their manager once; and the workspace's badges, awarded to
people.

| | |
|---|---|
| Edition | community |
| Group | organisation |
| Depends on | employees |
| Schema version | 11 |

## The rules the database keeps

- A training's code is one per workspace, folded; its kind internal,
  external or statutory; its validity 1 to 600 months or none; never
  deleted.
- A record names a training or a title of its own, one of the two, never
  expiring before it was gained; never changed: replaced once by the record
  that corrects it, its file only cleared; never deleted.
- A badge award is revoked once, kept with who and when; a card holds a
  badge once while the award stands (a unique key the revocation clears).
- An outside session keeps the digest of a link secret and the moment it
  stops. The cookie is that secret, never the learner's id. Erasing the
  learner clears the digest.
- A code mailed to an address keeps the code's digest and the address's
  pseudonym, and no screen or alert rule reads either. A new code ends the
  address's codes before it, so one code is live at a time. A code is deleted
  when it is spent, and the sweeper takes the ones past their minutes, so the
  table holds only what can still be used.
- An address is mailed at most five codes an hour, whoever asks. The count is
  one row under the address's pseudonym, swept an hour on.

## The rules the code keeps

- A record's expiry is the day plus the training's validity unless typed; a
  correction names a record of the same person still standing, and marks it
  replaced in the same write.
- Where a record stands is read, never kept: expired, due within 30 days,
  valid, or lasting with no expiry. The list is newest completed first and
  shows the records still standing.
- The bell's four rules: a certificate due and one expired, each to the
  person (their account) and to their manager (the manager's account,
  through employees' published link), once a certificate and window.
- An award's badge name and icon and who gave it are read through the links.
  Revoking one already revoked changes nothing and is no fault.
- A year's figures (completed, hours, expired) through the published door,
  for the annual quality report (spec 102).

## Courses (spec 168)

A course has a folded code, a title, a summary, an optional training, an
optional method and ISO code, and a pass mark from 1 to 100 (80 when none
is given). Publishing freezes the open revision and starts the next number.
One draft at a time. A published revision refuses every change and every
delete. A course is put away, never deleted. Naming a method is refused
where the laboratory's module is off.

A lesson belongs to one revision, in order: text, a PDF, a video (MP4 or
WebM) or an http(s) link. A PDF and a video name a file already kept. A
published revision's lessons do not change. Video uploads use their own
limit (`XLARGE_LARGEST_MEDIA_MB`, 64, or 0 to turn them off) and are played
in place with one byte range. The default stays small because the door holds
the body in memory; an operator raises it explicitly for a longer film. The
ordinary 25 MB upload, and every ordinary download, stay as they are. HTML is
still refused.

A quiz is five to ten single-choice questions. The server marks an integer
percent, `correct * 100 / total`, so four of five is 80. The client never
sends a score, and a learner's read never includes the correct choice. A
failed attempt is kept. A retake is a new attempt. The first pass writes
one training record in the same transaction; a second pass of that revision
writes no second record. Where the course names a method, that transaction
also writes one competence row. The row is evidence. It does not authorise
the method, and `may_run` still refuses until a manager authorises it in
`lab_methods`. A second pass of that revision writes no second row. An
attempt's answers and its score are the person's. The chain names the
published revision, the assignment, the attempt and the competence record.
Publishing remembers the revision, so the entry holds the revision, the
course and its number as well as that it was published. The attempt's
answers and score are marked personal: the entry says they were given and
keeps neither value. An assignment's history opens from the assignments
list, and a competence record's from the competence list and from a
method's evidence, because those rows are those records. A course row is
the course and an enrolment is not an attempt, so the revision's history
and the attempt's history are opened with those records' own ids.

Evidence can also be recorded by hand: a method, or a free title where the
laboratory's module is off, with an ISO code of `iso-iec-17025` or
`iso-15189` or none. A wrong row is corrected by a new one that names it;
the earlier row stays and is marked replaced, once. Where it stands —
expired, due within 30 days, valid, or lasting — is read from the expiry,
the same bands as a certificate. The competence screen lists it. A staff
card shows the person's courses and evidence. The authorisation screen
shows the evidence beside who may run a method, and still does not write
that authorisation.

A course is assigned to one platform role or one staff card, with a due
day. Saving a role enrols the active accounts that hold it then, through
each account's staff card, and says how many had none. A later joiner is
not enrolled until an admin assigns again. The same course and target a
second time adds only the people who were not there. Overdue is read: the
due day is before today and the revision published now has not been passed.
The bell adds two rules beside the certificate's four: due within seven
days, and overdue, each to the person and to their manager, once an
enrolment and a window.

A published course can be opened on the site for an outside learner, who
signs up with an e-mail and is not enrolled as staff. The address is proved
first: a code is mailed to it, for ten minutes and five tries, and the answer
is the same whether or not a learner has it. A new code ends the one before,
and an address is mailed five codes an hour at most; an ask past that gets
the same answer and no mail. A learner's session before ends only when the
code comes back. The site has no courses while the workspace's trainings
module is off: `/learn` answers 404. The price is whole
minor units of the workspace's currency (2500 is 25.00 lira and 2,500 yen),
or none when the course is free. A priced course is paid through the
pay link: Demo, a bank transfer, or iyzico. The course opens when the
payment is done or the transfer is chosen. Progress is one row per lesson
and is kept.

## Screens

Trainings and certificates (by standing, searched, one recorded), the
training catalogue, badges (added, awarded), a staff card's trainings
and badges on its screen, the course editor, the courses to take, my
training, an administrator's course results, and competence evidence.
An assignment row and a competence row open that record's history. The
help article `trainings.learning` names these screens in en, tr and de.

## Tested

`tests/learning.rs` (a folded code, the pass mark, a frozen revision, the
next draft, archive that keeps the row, a stale save, a method refused
where there is no laboratory, staff and an operator refused, lessons in
order, a bad link and a file of the wrong kind, and a published lesson that
cannot change, a quiz that passes at 80 and writes one record, a failed
attempt kept for a retake, a client score refused, and a score nobody else
can read, an assignment that reaches a role once and is overdue the next
day, a passed course that records competence and still does not authorise
the method, and an expired record corrected once),
`tests/chain.rs` (the chain names the revision, the assignment, the attempt
and the competence record, and the attempt's entry keeps no answers) and
`tests/rules.rs` (twelve months banded and rung once to two, a forklift
card, the due count, newest first, a correction once, a badge held once and
renamed through the link, revoked twice, two workspaces) and
`src/apps/web/tests/trainings.spec.ts` (at a phone's width and a laptop's)
and `src/apps/web/tests/lms.spec.ts` (a published course, an assignment
and its history, my training, and competence evidence, at both widths).

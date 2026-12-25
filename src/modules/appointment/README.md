# appointment

Appointments (spec 125): the kinds of appointment a workspace offers, with
their length, how many at once and the days and hours they are offered in;
the slots of their grid, read, never kept; appointments booked on it by the
staff or by a customer in the portal; done, cancelled or a no-show; on the
month.

| | |
|---|---|
| Edition | community |
| Group | commercial |
| Depends on | partners; uses attendance (the working days) |
| Schema version | 1 |

## The rules the database keeps

- An appointment is booked first, then done, cancelled or a no-show, from
  booked only; every write names the version it read; it is never deleted.
- A booked appointment holds its type, start and customer once (a unique
  key a cancellation clears): one customer holds a slot once.
- A type ends after it starts; nothing of it is deleted.

## The rules the code keeps

- A start lies on its type's grid (its days, its hours cut into its
  length) and has not passed.
- A booking takes a place on the slot's own row (`appointment_slot`) where
  one is left, in the statement that books it; a cancellation gives it
  back. Two bookings at once meet on that row (`just rehearse
  appointments`).
- Whoever takes an appointment has no other booked one then; every
  booking that names a person touches their day's row
  (`appointment_taker_day`), so two at once meet there.
- The portal books only a type marked for it, and only once the owner has
  turned booking in the portal on; a customer sees and cancels only their
  own, up to the owner's hours before (24 unless set), and never who takes
  it or the staff's note.

## Screens

Appointments, one appointment, the types with the owner's switch, one type
with today's slots; in the portal: my appointments, one of them, the free
times of the next two weeks, one free time.

## Tested

`tests/rules.rs` (a slot of two full after two and freed by a
cancellation, one customer a slot once, the grid, whoever takes it, the
outcomes, the portal for one customer and not another, two workspaces),
`scripts/rehearse/appointments.sh` (eight at once for a slot's last place,
over two servers) and `src/apps/web/tests/appointments.spec.ts` (at a
phone's width and a laptop's).

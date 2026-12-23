# workplace

The workplace (spec 129): the cafeteria's menus and who will eat, catering
with its month's figures, and cleaning on a schedule.

| | |
|---|---|
| Edition | community |
| Group | organisation |
| Depends on | employees; uses partners for a catering's supplier and currency for the places of its cost |
| Schema version | 3 |

## The rules the database keeps

- A menu is one a company, day and meal (breakfast, lunch, dinner). The first
  company keeps the original `day_meal` id; another company's id carries its
  company, so both can have the same day and meal.
- Who will eat is one row a menu and a person, its id both. The kitchen sees
  names, never the accounts' email addresses.
- A catering's heads are from none to 100,000, its cost each none or more.
- Each time a cleaning task is done is a row of its own, one a task and a
  day even when the record id is chosen by hand, never changed nor deleted.
- Every change names the version it read, including the cut-off hour.
- Menus, settings, catering, areas and tasks belong to one company; a narrowed
  session sees only its companies. Marks and done rows follow their parent.

## The rules the code keeps

- A person marks only themself, and only until the day's cut-off hour (10
  unless the workspace says), where the workspace is, at the server's
  instant.
- How many will eat, a catering's cost, a month's heads and cost, and when
  a task is due are worked out when read, never kept. A cost is at the places
  the workspace's currency has.
- A task is due its schedule's step after the last time it was done, or
  after the day it was made; one done once is done. Its assignee is an
  employee of this workspace who is still here, read through employees'
  door.

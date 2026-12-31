# assets

The fixed-asset register (spec 114): assets with their code, category, the
day acquired, cost, salvage value and useful life; in use, in repair or
retired; in one member of staff's custody at a time, with the history kept;
their straight-line depreciation plan month by month; and each month told to
the books once per asset and month.

| | |
|---|---|
| Edition | community |
| Group | commercial |
| Depends on | employees |
| Uses | currency |
| Schema version | 2 |

## The rules the database keeps

- A code is one of a code inside one company, folded: DB-001 and db-001 are
  one asset there. Another company may use the same code.
- What it cost is more than nothing; its salvage value is not below nothing
  and below what it cost; its life is 1 to 1200 months.
- An asset moves in use → in repair and back, and to retired from either;
  retired is final.
- Once a month of it is in the books, its cost, salvage, life, day and
  category no longer change.
- A custody ends no earlier than it started, and ends once; a month told to
  the books is never changed or deleted, and is one per asset and month
  (unique).
- Nothing is deleted: an asset, its custody, a category (put away instead).

## The rules the code keeps

- A hand-over moves the asset's holder at the version read, ending the
  custody before and starting the new in the same transaction: the asset's
  row is the guard (`just rehearse fleet`).
- The plan is read, never kept: (cost − salvage) ÷ life at the places the
  workspace's currency has, the last month taking what is left, from the
  month after acquisition. Where that rounding would pass the total the months
  are even instead, a unit apart at most: 1,000 yen over 60 months is 17s and
  16s. There is none from the month it was retired in. A month in
  the books keeps the amount it was told with; the months still to come share
  what is left, so the plan's sum is the cost less the salvage value.
- The nightly run catches up every ended month, once per asset and
  month. Closed months wait for reopening (`asset.depreciation`: the category's expense account against its
  accumulated depreciation), the month's row and the entry due in one
  transaction.

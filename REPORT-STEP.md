# The assistant's last step

Measured from the browser on a Mac, debug builds, the walks' model. "Crowded": slow cores, two server threads, six walks. CI was not run, and its log does not name the slow request.

## Last press to "done", seconds

| | idle | slow, cold | slow, warm | crowded, cold |
|---|---|---|---|---|
| write, then "Done by you" | 0.1 | 0.2 | 0.2 | 1.2 |
| workspace names, 789 tables | 0.16 | 0.82 | 0.8–1.0 | 1.4 |
| **earlier steps' names** | 0.07 | 0.29 | 0.3 | **10.5** |
| model | 0.02 | 0.07 | 0.07 | 0.14 |
| press to "done" | 0.4 | 1.5 | 1.4–1.8 | **13.4**, 13.4 |
| after the change | – | 0.9 | 0.8–0.9 | **3.0, 5.7** |

Each turn asked all 789 tables whose record each earlier step's was, for a card that does not exist after the last step. I reached 13 seconds, not twenty. I found no start-up job in the way. The write is already said when it is done ("Done by you"); the word "done" comes with the model's turn. Left so.

## Changed

- Earlier names are read only where shown: a card, the model's words, a form it opens.
- The 789 reads go in about nine requests. Still the largest part: 0.5 s on slow cores.
- The walks' model closed idle connections after five seconds; one crowded run lost a step to it. Fixed in the stand-in.
- A failed walk keeps `server.log`: its own time and the half minute after. Seen on a walk failed on purpose; the CI steps have not run.

## Left

- An ordinary workspace does the same reads: a turn took 0.27 s idle here. A release build and a database over a socket were not measured.
- A card still asks every table for each unnamed record on it.
- The opened form's name has no test of its own.

## Checks

`just lint` was green before the last commit. `just test-fast` stopped at one red test of mine, since fixed; all `xlarge-platform` tests then passed. `xlarge-server`: 893 of 1005 passed, 0 failed, stopped for time. Crates after the platform and both fixtures were not run.

Scratch files: `target/step/`.

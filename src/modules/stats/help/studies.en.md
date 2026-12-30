+++
id = "stats.studies"
module = "stats"
lang = "en"
title = "Gauge studies, capability and experiments"
screens = ["stats.studies", "stats.msa", "stats.capabilities", "stats.capability", "stats.experiments", "stats.experiment"]
asks = ["open a gauge study", "read a capability index", "read a factorial's effects"]
+++
A **gauge study** measures the same parts, by the same operators, more than once. A **capability study** compares a characteristic with its limits. An **experiment** is a full factorial: every combination of the factors, the same number of times.

## How to do it
1. Under **Gauge studies**, press **Open a study**. Enter **Name** and **Characteristic**. Give one reading per line in this order — operator, part, repeat, value. For example, A, 1, 1, 0.29. Use the same repeats for each operator and part.
2. Open the study. The limits apply to **%GRR**. Below 10 is acceptable, 10 to 30 conditional and above 30 unacceptable. **Distinct categories** is a separate count.
3. Under **Process capability**, press **Open a capability study**. Enter the name, characteristic, at least one limit and one value per line. Open the study for Cpk, Ppk and the histogram. Cp and Pp need both limits.
4. Under **Factorial experiments**, press **Open an experiment**. Enter a name and the factors, for example A, B, C. Enter one run per line, with commas between the response and each factor level (-1 or 1). Open the experiment for the mean and effects.

## Good to know
- The figures are worked out when you open the study. They are not stored.
- The runs of an experiment are put into an order once, when it is opened, and that order stays.
- A factorial here is a full 2^k, from two factors up to six. A missing combination is refused.

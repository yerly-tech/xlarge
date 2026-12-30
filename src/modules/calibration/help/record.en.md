+++
id = "calibration.record"
module = "calibration"
lang = "en"
title = "Putting an instrument under calibration and recording a calibration"
screens = ["calibration.list", "calibration.enrol_form", "calibration.record_form", "calibration.due"]
asks = ["log a calibration certificate", "which instruments are due for calibration", "can't enter results, instrument calibration expired"]
+++
A result can be entered with an instrument only if its calibration holds that day. These screens put instruments under calibration control and record each calibration from its certificate.

## How to do it
1. In the menu, under **Quality**, open **Calibration**. The instrument must first be in the **Equipment** register.
2. For a new instrument, press **Put under calibration**, choose the **Instrument**, fill in **Every (days)** and press **Save**.
3. When a certificate arrives, press **Record a calibration**. Fill in **Instrument**, the **Calibrated** day, **Result** and **Certificate number**, then press **Save**. Left empty, **Due** is worked out from the calibration day and the interval.
4. For instruments due within thirty days, or already overdue, open **Due soon**; the soonest is at the top.

## Good to know
- The **Today** column shows where each instrument stands today. Only one that is **In date** can be used for a result; one never put under calibration cannot.
- The due day itself still counts; the day after does not.
- A calibration older than the one in force is kept on record but does not replace it.
- A calibration record cannot be changed or deleted. These screens do not yet let you correct a certificate, change the interval or end calibration control.
- An instrument is put under calibration once. Only an Owner or a Manager does that.
- If a larger instrument is under calibration and blocked, its parts are blocked too.

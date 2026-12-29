import assert from "node:assert/strict";
import test from "node:test";
import { amountIn, confirmation, fieldsOf, reviewBatch } from "../src/assistant-step.ts";
import { UNKNOWN } from "../src/write-key.ts";

// What the door says beside an answer (`write-key.ts`).
const of = (became, repeat = false) => ({ became, repeat });
const DONE = of("done");
const WAITS = { ...of("waiting"), request: "one" };

const input = { partner: "partner:7", amount: "120.00", paidOn: "2026-12-22", extra: false, phone: "private" };
const step = {
  action: "invoice.record_payment",
  outcome: "waiting",
  input,
  preview: {
    partner: { label: "sales.field.partner", value: "Acme" },
    amount: { format: "money", value: input.amount },
    paidOn: { format: "date", value: input.paidOn },
    phone: { value: "[masked]" },
  },
};

test("read every input before pressing, and send the original values once", async () => {
  const calls = [];
  const card = confirmation(step, async (...args) => {
    calls.push(args);
    args[5].receive({}, DONE);
    return true;
  });
  assert.deepEqual(fieldsOf(step).map(({ label, value, format }) => [label, value, format]), [
    ["sales.field.partner", "Acme", undefined],
    ["amount", "120.00", "money"],
    ["paidOn", "2026-12-22", "date"],
    ["extra", false, undefined],
    ["phone", "[masked]", undefined],
  ]);
  assert.equal(calls.length, 0);
  assert.equal(await card.take(), true);
  assert.equal(calls.length, 1);
  assert.deepEqual(calls[0].slice(0, 2), [step.action, input]);
});

test("two presses while the first is pending make one write", async () => {
  let calls = 0;
  const card = confirmation(step, async (...args) => { args[5].receive({}, DONE); return ++calls === 1; });
  await Promise.all([card.take(), card.take()]);
  assert.equal(calls, 1);
});

test("cancel and acknowledging a saved draft never write", async () => {
  const send = () => assert.fail("unexpected write");
  const card = confirmation(step, send);
  card.cancel();
  await card.take();
  await confirmation({ ...step, outcome: "done", needsConfirm: true }, send).take();
});

test("a refusal leaves the same card available to retry", async () => {
  let attempts = 0;
  const card = confirmation(step, async (...args) => { args[5].receive({}, DONE); return ++attempts > 1; });
  assert.equal(await card.take(), false);
  assert.equal(await card.take(), true);
});

test("empty optional fields are omitted without changing the call", () => {
  const input = { day: null, note: "", active: false, amount: 0 };
  assert.deepEqual(fieldsOf({ input }).map((field) => field.key), ["active", "amount"]);
  assert.equal(input.day, null);
});

test("two independent presses resume once and carry no result values", async () => {
  const other = { ...step };
  const resume = { keys: ["first", "second"] };
  const calls = [];
  const batch = reviewBatch({ steps: [step, other], resume }, async (action, input, _, __, ___, review) => {
    calls.push([action, input, review.key]);
    review.receive({ id: "private" }, DONE);
    return true;
  }, () => true, () => {});
  await batch.card(other).take();
  assert.deepEqual(calls, [[step.action, input, "second"]]);
  await batch.card(step).take();
  assert.deepEqual(calls.slice(1), [[step.action, input, "first"], ["agents.ask", { resume }, undefined]]);
});

for (const reason of ["closed", "repeated", "failed", "cancelled"]) {
  test(`${reason} does not continue or rearm the step`, async () => {
    let calls = 0;
    const batch = reviewBatch({steps:[step],resume:{keys:["one"]}}, async (_, __, ___, ____, refused, review) => {
      calls++;
      if (reason === "failed") { refused({ code: "action.bad_input" }); return false; }
      if (reason === "closed") batch.stop();
      review.receive({}, of("done", reason === "repeated"));
      return true;
    }, () => true, () => assert.fail("continued"));
    const card = batch.card(step);
    if (reason === "cancelled") card.cancel();
    await card.take();
    await card.take();
    assert.equal(calls, reason === "cancelled" ? 0 : 1);
  });
}

test("switching back retries the same card and key", async () => {
  const keys = [];
  const batch = reviewBatch({ steps: [step], resume: { keys: ["first"] } },
    async (action, _, __, ___, refused, review) => {
      if (action === "agents.ask") return true;
      keys.push(review.key);
      if (keys.length === 1) { refused({ code: "agents.review_company" }); return false; }
      review.receive({}, DONE);
      return true;
    }, () => true, () => {});
  const card = batch.card(step);
  assert.equal(await card.take(), false);
  assert.equal(card.error().code, "agents.review_company");
  assert.equal(await card.take(), true);
  assert.deepEqual(keys, ["first", "first"]);
});

for (const repeated of [false, true]) {
  test(`a second approval blocks the whole batch (repeat ${repeated})`, async () => {
    const other = { ...step };
    const calls = [];
    const batch = reviewBatch({ steps: [step, other], resume: { keys: ["first", "second"] } },
      async (action, _, __, ___, ____, review) => {
        calls.push(action);
        if (review.key === "first") review.receive({ waiting: true, request: "one", repeated }, { ...WAITS, repeat: repeated });
        else review.receive({}, DONE);
        return true;
      }, () => true, () => assert.fail("continued"));
    await batch.card(step).take();
    await batch.card(other).take();
    await batch.card(step).take();
    assert.equal(batch.card(step).state(), "approval");
    assert.deepEqual(calls, [step.action, step.action]);
  });
}

test("a standalone card also reads the approval answer", async () => {
  const card = confirmation(step, async (_, __, ___, ____, _____, result) => {
    result.receive({ waiting: true }, WAITS);
    return true;
  });
  await card.take();
  assert.equal(card.state(), "approval");
  assert.equal(await card.take(), false);
});

for (const decision of ["approved", "refused"]) {
  test(`checking a mixed batch reports ${decision} without another write`, async () => {
    const pending = { ...step, reviewKey: "pending" };
    const resume = { keys: ["first", "pending"] };
    const calls = [];
    let answer;
    const batch = reviewBatch({ steps: [step, pending], resume }, async (action, input, _, __, ___, review) => {
      calls.push(action);
      if (action === "agents.review_status") {
        assert.deepEqual(input, { key: "pending", action: step.action });
        review.receive({ [decision]: true }, of(decision));
      } else if (action === "agents.ask") {
        assert.deepEqual(input, { resume });
        review.receive(decision === "refused" ? { stopped: "agents.approval_refused" } : {});
      } else if (review.key === "pending") review.receive({ waiting: true }, WAITS);
      else review.receive({}, DONE);
      return true;
    }, () => true, (body) => { answer = body; });
    await batch.card(pending).take();
    await batch.card(step).take();
    assert.equal(answer, undefined);
    await batch.card(pending).check();
    assert.deepEqual(calls, [step.action, step.action, "agents.review_status", "agents.ask"]);
    assert.equal(answer.steps[0].outcome, "done");
    assert.equal(answer.steps[1].outcome, decision === "approved" ? "done" : "refused");
  });
}

test("a repeated pending press may check the decision but never starts another continuation", async () => {
  const calls = [];
  const batch = reviewBatch({ steps: [step], resume: { keys: ["same"] } }, async (action, _, __, ___, ____, review) => {
    calls.push(action);
    if (action === step.action) review.receive({ waiting: true, repeated: true }, { ...WAITS, repeat: true });
    else review.receive({ approved: true }, of("approved"));
    return true;
  }, () => true, () => assert.fail("continued twice"));
  const card = batch.card(step);
  await card.take();
  await card.check();
  assert.equal(card.state(), "approved");
  assert.deepEqual(calls, [step.action, "agents.review_status"]);
});

test("dismissing a standalone screen review lets the person open it again", async () => {
  let calls = 0;
  const batch = reviewBatch({ steps: [step] }, async (...args) => { args[5].receive({}, DONE); return ++calls === 1; }, () => true, () => {});
  assert.equal(batch.card(step).dismiss(), true);
  assert.equal(calls, 0);
  assert.equal(await batch.card(step).take(), true);
  assert.equal(calls, 1);
});

test("a card without a continuation is not sent once its view is gone", async () => {
  let here = true;
  const batch = reviewBatch({ steps: [step] }, () => assert.fail("unexpected write"), () => here, () => {});
  here = false;
  assert.equal(await batch.card(step).take(), false);
  assert.equal(batch.card(step).state(), "cancelled");
});

test("a card shows what the product worked out beside what was given", () => {
  const line = {
    action: "sales.add_line",
    outcome: "waiting",
    input: { id: "x7k2", qty: "10" },
    preview: {
      id: { label: "sales.field.quote", value: "TKF-2026-0001" },
      unitPrice: { label: "sales.field.unit_price", value: "42.50", format: "money", currency: "EUR" },
    },
  };
  assert.deepEqual(fieldsOf(line).map(({ key, value, currency }) => [key, value, currency]), [
    ["id", "TKF-2026-0001", undefined],
    ["qty", "10", undefined],
    ["unitPrice", "42.50", "EUR"],
  ]);
  assert.deepEqual(line.input, { id: "x7k2", qty: "10" });
});

test("an amount names a currency only where the write says one", () => {
  // A payment of an invoice in dollars gives no currency: the figure stands alone.
  assert.deepEqual(amountIn("amount", undefined), { format: "decimal" });
  assert.deepEqual(amountIn("amount", ""), { format: "decimal" });
  assert.deepEqual(amountIn("amount", "USD"), { format: "money", currency: "USD" });
  assert.deepEqual(amountIn("money", undefined), { format: "money", currency: undefined });
  assert.deepEqual(amountIn("decimal", "EUR"), { format: "decimal", currency: "EUR" });
});

test("a module's own waiting field is a finished write", async () => {
  // purchase.submit answers whether the order waits for its approver.
  for (const answer of [{ id: "p1", waiting: true }, { id: "p1", waiting: true, repeated: true }, { approved: true, repeated: true }]) {
    const card = confirmation({ ...step, action: "purchase.submit" }, async (_, __, ___, ____, _____, result) => {
      result.receive(answer, DONE);
      return true;
    });
    assert.equal(await card.take(), true);
    assert.equal(card.state(), "taken");
  }
});

test("nothing an answer carries makes a finished write a pending one", async () => {
  // Only the door says an approval is waited for, and it says so beside the answer.
  const answer = { id: "note:first", waiting: false, $approval: "ordinary" };
  for (const body of [answer, { ...answer, waiting: true, request: "ordinary" }]) {
    const alone = confirmation(step, async (_, __, ___, ____, _____, result) => {
      result.receive(body, DONE);
      return true;
    });
    assert.equal(await alone.take(), true);
    assert.equal(alone.state(), "taken");
    const asked = [];
    const batch = reviewBatch({ steps: [step], resume: { keys: ["one"] } }, async (action, _, __, ___, ____, review) => {
      asked.push(action);
      review.receive(body, DONE);
      return true;
    }, () => true, () => {});
    await batch.card(step).take();
    assert.equal(batch.card(step).state(), "taken");
    assert.deepEqual(asked, [step.action, "agents.ask"]);
  }
});

test("a price that moved is not written, and the next press carries the fresh card", async () => {
  const line = {
    action: "sales.add_line", outcome: "waiting", reviewKey: "review.1.c.n.old", input: { id: "q1", qty: "10" },
    preview: { unitPrice: { value: "42.50", format: "decimal", currency: "EUR" } },
  };
  const calls = [];
  const card = confirmation(line, async (action, input, _, __, refused, review) => {
    calls.push([action, review.key ?? input.key]);
    if (action === "agents.review_again") {
      assert.deepEqual(input, { key: "review.1.c.n.old", action: line.action, input: line.input });
      review.receive({ reviewKey: "review.1.c.n.new", preview: { unitPrice: { value: "99.00", format: "decimal", currency: "EUR" } } });
      return true;
    }
    if (review.key.endsWith("old")) { refused({ code: "agents.review_moved" }); return false; }
    review.receive({}, DONE);
    return true;
  });
  assert.equal(await card.take(), false);
  assert.equal(card.error().code, "agents.review_moved");
  assert.equal(fieldsOf(card.step()).find(({ key }) => key === "unitPrice").value, "99.00");
  assert.equal(await card.take(), true);
  assert.deepEqual(calls, [
    ["sales.add_line", "review.1.c.n.old"],
    ["agents.review_again", "review.1.c.n.old"],
    ["sales.add_line", "review.1.c.n.new"],
  ]);
});

test("a card that cannot be shown whole is never sent", async () => {
  for (const blocked of ["agents.card_hidden", "agents.card_unread", "agents.card_unnamed", "agents.card_unrecognised", "agents.card_unknown_field", "agents.card_field_twice"]) {
    let sent = 0;
    const card = confirmation({ ...step, blocked }, async () => { sent += 1; return true; });
    assert.equal(await card.take(), false);
    assert.equal(sent, 0);
    assert.equal(card.state(), "ready");
  }
});

test("a field the write clears is on the card, and one not given is not", () => {
  const changed = { action: "partners.update", outcome: "waiting", input: { name: "Acme", phone: null, note: "", vat: undefined } };
  assert.deepEqual(fieldsOf(changed).map(({ key, removed }) => [key, removed]),
    [["name", false], ["phone", true], ["note", true]]);
  // Nothing is removed from a record that does not exist yet.
  const made = { ...changed, action: "partners.create" };
  assert.deepEqual(fieldsOf(made).map(({ key }) => key), ["name"]);
});

test("a record's name stands beside the id that is stored, never in its place", () => {
  const noted = {
    action: "sales.create_quote", outcome: "waiting", input: { note: "id-1", door_code: "7", street_number: "12", partner: "id-1" },
    preview: {
      note: { value: "id-1", records: { "id-1": "Delta Labs" } },
      door_code: { value: "7", unknown: true },
      street_number: { value: "12", twice: true },
      partner: { value: "Delta Labs" },
    },
  };
  assert.deepEqual(fieldsOf(noted).map(({ key, value, records, unknown, twice }) => [key, value, records, unknown, twice]), [
    ["note", "id-1", [{ id: "id-1", name: "Delta Labs" }], false, false],
    ["door_code", "7", [], true, false],
    ["street_number", "12", [], false, true],
    ["partner", "Delta Labs", [], false, false],
  ]);
});

test("a write whose child asked waits, whatever its own answer looks like", async () => {
  // A plugin's write hands its input on. Its answer names a record as a
  // finished write's does, and only the door's header says that it waits.
  const answer = { id: "relayed" };
  let decided = [{}, UNKNOWN];
  const asked = [];
  const card = confirmation({ ...step, reviewKey: "review.1.c.n" }, async (action, _, __, ___, ____, review) => {
    asked.push(action);
    if (action === "agents.review_status") review.receive(...decided);
    else review.receive(answer, { ...WAITS, request: "first-request second-request" });
    return true;
  });
  assert.equal(await card.take(), false);
  assert.equal(card.state(), "approval");
  decided = [{ waiting: true }, WAITS];
  await card.check();
  assert.equal(card.state(), "approval");
  decided = [{ approved: true, id: "q1" }, of("approved")];
  await card.check();
  assert.equal(card.state(), "approved");
  assert.deepEqual(asked, [step.action, "agents.review_status", "agents.review_status"]);
});

test("while the door says that a write waits, nothing in its answer says otherwise", async () => {
  // The body of a first press is the action's own: a plugin may call its
  // fields as the door calls what became of a request.
  for (const body of [{ approved: true }, { refused: true }, { approved: true, repeated: true, id: "q1" }]) {
    const asked = [];
    let decided = [{ waiting: true }, WAITS];
    const send = async (action, _, __, ___, ____, review) => {
      asked.push(action);
      if (action === "agents.review_status") review.receive(...decided);
      else if (action === "agents.ask") review.receive({ words: "next" });
      else review.receive(body, WAITS);
      return true;
    };
    const batch = reviewBatch({ steps: [step], resume: { keys: ["review.1.c.n"] } }, send, () => true, () => {});
    const card = batch.card(step);
    assert.equal(await card.take(), false);
    assert.equal(card.state(), "approval", JSON.stringify(body));
    await card.check();
    assert.equal(card.state(), "approval");
    // Not a repeat, whatever it says: the batch goes on once it is approved.
    decided = [{ approved: true }, of("approved")];
    await card.check();
    assert.equal(card.state(), "approved");
    assert.deepEqual(asked, [step.action, "agents.review_status", "agents.review_status", "agents.ask"]);
  }
});

test("a repeat reads as decided only from what the door says of its request", async () => {
  for (const [said, state] of [["waiting", "approval"], ["approved", "approved"], ["refused", "refused"]]) {
    for (const body of [{}, { approved: true }, { refused: true }]) {
      const card = confirmation({ ...step, reviewKey: "review.1.c.n" }, async (_, __, ___, ____, _____, review) => {
        review.receive(body, { ...WAITS, ...of(said, true) });
        return true;
      });
      assert.equal(await card.take(), false);
      assert.equal(card.state(), state, `${said} ${JSON.stringify(body)}`);
    }
  }
});

test("a finished write that calls itself a repeat still carries its batch on", async () => {
  const asked = [];
  const send = async (action, _, __, ___, ____, review) => {
    asked.push(action);
    review.receive({ id: "q1", repeated: true }, DONE);
    return true;
  };
  await reviewBatch({ steps: [step], resume: { keys: ["one"] } }, send, () => true, () => {}).card(step).take();
  assert.deepEqual(asked, [step.action, "agents.ask"]);
});

test("the batch says of each step what the door said, never what its answer calls itself", async () => {
  // A plugin's stored quote whose own answer has `refused: true` is written.
  for (const [body, outcome, shown] of [
    [{ id: "q1", refused: true }, DONE, ["done", undefined]],
    [{ id: "q1", approved: true }, DONE, ["done", undefined]],
    [{ id: "q1", approved: true }, of("refused"), ["refused", "agents.approval_refused"]],
    [{ id: "q1", refused: true }, of("approved"), ["done", undefined]],
  ]) {
    let answer;
    const send = async (action, _, __, ___, ____, review) => {
      review.receive(action === "agents.ask" ? { words: "next" } : body, outcome);
      return true;
    };
    const batch = reviewBatch({ steps: [step], resume: { keys: ["one"] } }, send, () => true, (body) => { answer = body; });
    await batch.card(step).take();
    const [said] = answer.steps;
    assert.deepEqual([said.outcome, said.code], shown, JSON.stringify([body, outcome]));
    if (shown[0] === "done") assert.equal(said.became, outcome.became);
  }
});

test("an answer that does not say what became of the write is never a finished one", async () => {
  const asked = [];
  let status = [{ approved: true }, UNKNOWN];
  const batch = reviewBatch({ steps: [step], resume: { keys: ["one"] } }, async (action, _, __, ___, ____, review) => {
    asked.push(action);
    if (action === "agents.review_status") review.receive(...status);
    else if (action === "agents.ask") review.receive({ words: "next" }, DONE);
    else review.receive({ id: "q1" });
    return true;
  }, () => true, () => {});
  const card = batch.card(step);
  assert.equal(await card.take(), false);
  assert.equal(card.state(), "unknown");
  assert.equal(await card.take(), false, "it is not sent again");
  await card.check();
  assert.equal(card.state(), "unknown");
  // The person may still ask, and the batch goes on once it is known.
  status = [{ id: "q1" }, DONE];
  await card.check();
  assert.equal(card.state(), "taken");
  assert.deepEqual(asked, [step.action, "agents.review_status", "agents.review_status", "agents.ask"]);
});

+++
id = "agents.assistant"
module = "agents"
lang = "en"
title = "Having the assistant do something"
screens = ["agents.assistant", "agents.lendings"]
asks = ["can the AI do tasks for me", "give the AI permission to draft quotes", "stop the AI bot from acting for me"]
+++
The **Assistant** does a piece of work for you from your words, such as "draft a quote for two sampling visits for Acme Chemicals". It works only with the authority you lent it, and appears once the workspace's owner has set up a model.

## How to do it
1. First open **What I lent the assistant** in the **Account** group, pick a set under **What the assistant may do** and press **Lend**.
2. Open **Assistant** in the **Daily work** group, type your request in **What should it do?** and press **Ask**.
3. Every step it took is listed; go to a record it made with **Open**.
4. If a step waits for you, press **Do it** to review it. In the bubble the card opens directly. Check the fields, such as the quote's number and the price on a new line, and press **Yes, go ahead** to run the step in your name, or **Cancel** to send nothing. The card shows what will be saved. If something on it changes before you press, such as a price, nothing is saved: the card shows the new value and you press again. **Will be removed** marks a field the step empties. If a part of the step cannot be shown to you, it cannot be run from the card.
5. Each change waits for you. After a step succeeds, the assistant uses its result to prepare the next. Each needs its own press. Closing the bubble or cancelling stops the request. Completed changes remain. If the connection drops after a press, check the record before asking again.
6. In a workspace with several companies, check the company on the card. If you switch companies, the step stays open. Switch back to run it. If an older card has expired, ask again.
7. Some actions also wait for a second person's approval. The owner chooses which on **Approval tiers**. For these your press makes no change yet: it sends one request to the person who decides. Choose **Check approval** to see the decision. The assistant continues only when every change in this group has succeeded. A refusal stops it.

## Good to know
- The assistant can do nothing you could not; it does only what the lent set names, and only so many calls an hour.
- **Take back** ends a lending whenever you like, and the assistant stops at once.
- The audit log records each change you approve in your name.
- An automation rule the assistant writes waits for your approval before it is saved.
- The assistant cannot ask for a scheduled job that posts, pays or sends to run now; a person presses it.

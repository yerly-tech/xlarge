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
4. If a step waits for you, press **Do it** to review it. In the bubble the card opens directly. Check the fields and press **Yes, go ahead** to run the step in your name, or **Cancel** to send nothing. If the step is refused, the card stays open and shows why.

## Good to know
- The assistant can do nothing you could not; it does only what the lent set names, and only so many calls an hour.
- **Take back** ends a lending whenever you like, and the assistant stops at once.
- Everything it does is written to the audit log in your name and the lending's.
- An automation rule the assistant writes waits for your approval before it is saved.
- The assistant cannot ask for a scheduled job that posts, pays or sends to run now; a person presses it.

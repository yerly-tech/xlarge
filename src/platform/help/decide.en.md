+++
id = "approvals.decide"
module = "approvals"
lang = "en"
title = "Approving, and handing it over"
screens = ["approvals.waiting", "approvals.request", "approvals.decide_form", "approvals.delegations"]
asks = ["where do I sign off pending requests", "on holiday, who approves for me", "turn down an order waiting for my OK"]
+++
Some work waits for somebody else's yes: an order above an amount, a stocktake difference. The **Approvals** screen shows what is waiting for your decision.

## How to do it
1. Open **Approvals** in the **Daily work** group of the menu.
2. The list shows **What** is asked, who it was **Asked by** and the role it **Needs**. Open a row.
3. On the request card, enter a reason if you wish, choose **Withdraw** for your own request or **Reject** for another request, then confirm. To approve, open **Decide** from the list and select the request and **Approve**.
4. Going on leave? On **Delegations**, **Lend my approval authority** gives your authority to somebody else for chosen days; **End now** ends it early.

## Good to know
- You cannot approve your own direct request. If your action starts an automatic request, the card shows who can decide it. Each step needs a different person. You may decide only if everyone else who could take this step is needed for a later step or nobody else qualifies. The decision history records this exception. Writing a rule or approving a script does not prevent you from deciding a request someone else triggered.
- Accepting your own agent’s proposal or loading an import you started alone counts as asking directly.
- You can reject a pending request if you started it, signed an earlier step or qualify for any remaining step. If someone leaves, the card shows which role another person needs to continue.
- If an approved action needs another approval, the same exception applies to everyone who requested or approved it earlier. Only active, unlocked accounts with access to the app in this company count. A visit without a session appears as “A visitor of the website”.
- A job that nobody started appears as “Automatic request”. For rules and script subscriptions saved before the upgrade, the original requester is unknown.
- From which amount a yes is needed is set by the owner on **Approval tiers**. A tier may also name any write of the build as its subject, and take its first step from a **rule table**.
- Every approval and rejection stays in the audit log with who decided it.
- Stock given out can wait for a yes too: on **Approval tiers**, give **Stock given out** a tier from the quantity that needs one. Below it, and with no tier, stock goes out at once.

My requests lists work you requested or set in motion. Completed requests stay on the list for 30 days. You can also open the list from an import while rows need approval.

The card and My requests show the reason for a decision. A refusal goes to the requester with its reason. A withdrawal goes to previous signers and those whose approval was pending. Refusing or withdrawing a purchase order returns it to draft. Returning it to draft also withdraws the request.

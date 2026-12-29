+++
id = "identity.people"
module = "identity"
lang = "en"
title = "Inviting people, and roles"
screens = ["identity.people", "identity.invite"]
asks = ["add a new user to our account", "what can each user role do", "invited colleague still shows as pending"]
+++
The **People** screen shows everyone who may sign in to the workspace, with their role and state. Owners and managers invite new people from here.

## How to do it
1. Open **People** in the **System** group of the menu and press **Invite**.
2. Type the person's **E-mail**, **Name** and **Role** and press **Invite**.
3. If mail is set up, the invitation arrives by e-mail. Otherwise copy the address and code shown once and share them privately. The code lasts ten minutes. If the code expires before the first sign-in, open the person and choose **Show a fresh code**. This replaces the previous code.
4. Open a person to change their role or, as an owner, search for a permission to add.

## Good to know
- Roles: an **Owner** may do everything; a **Manager** runs the business and invites people but does not own the workspace; an **Operator** and an **Accountant** do their work and see the people but cannot change them; **Staff** only look.
- Only an owner can make somebody else an owner.
- When a person's role changes, their open sessions end; they sign in again with the new role.
- A change of role also ends every code given out before it. When the new role may do more, a password somebody else set ends too, with the passkeys, authenticator apps, API keys and connected programs added after signing in with it or with a code you were shown, and the person's notifications, scheduled reports and rules stop. A permission or a delegation does the same, unless an owner set the password. What they made after a code sent to their own e-mail stays. Open the person: the page says how they get in now.
- When an owner stops being one, the API keys they made for others end. For anybody who is more than staff, the codes they showed that nobody has used and the passwords they set end too. A password chosen after signing in with such a password or code stays, unless another owner lowered them or closed their account. The owner who does that keeps their own ways in.
- An API key is made for yourself or, by an owner, for somebody who is not an owner.
- Somebody whose state is **Closed** cannot sign in, and gets no reminder mail and no browser notification.
- To hand over the workspace, make somebody an owner, let them sign in and choose their own password, then change your own role. The last owner who can sign in cannot be demoted or closed.

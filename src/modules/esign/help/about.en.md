+++
id = "esign.about"
module = "esign"
lang = "en"
title = "Electronic signatures"
screens = ["esign.list", "esign.rights", "esign.one"]
asks = ["generate the signing key", "who may sign a report", "check a signature"]
+++
A **signature** records what was signed, who signed it, and why. It is kept as it was written.

## How to do it
1. A manager or the owner opens **Signatures** under **Quality** and presses **Generate the key**. The private key stays sealed on the server.
2. The manager or owner opens **Who may sign**, selects the kind and meaning for a role or person and presses **Grant**. Only listed combinations are allowed.
3. On **Signatures**, name the document, the meaning, and your password again. Three wrong passwords lock signing for fifteen minutes.

## Good to know
- A document is signed two ways, and the signature is good only when both are. A workspace from before gets its new key by itself the next time somebody signs; older signatures stay as they are.
- Signatures cannot be changed or deleted. There is no button to revoke signing rights yet.
- Anyone can open the verification page for a signature, with no account. It shows the signer’s name and keeps the account ID private. You can use the public key on the page to check the signature offline. Earlier signatures require the original document.
- This is an ordinary electronic signature. A qualified one is not made here.

use super::*;

pub(super) fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "crm.whatsapp",
            permission: "crm.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The workspace's WhatsApp channel as the owner set it: the switch, this server's public address and the phone number id; never the tokens or the App Secret",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&whatsapp::shown(ctx.handle()).await?) })
            },
        },
        ActionDef {
            name: "crm.set_whatsapp",
            permission: "crm.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Turn the WhatsApp channel on or off, name this server's public https address, and give the phone number id, the access token, the App Secret and the verify token; the tokens and the secret are sealed and never shown again",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let before = whatsapp::shown(ctx.handle()).await?;
                    ctx.remember(&before);
                    out(&whatsapp::set(ctx.handle(), read(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "crm.receive_whatsapp",
            permission: "crm.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Keep one inbound WhatsApp call: a message on its lead, or the state of a reply. The words stay out of the chain",
            personal: &["userId", "phone", "profileName", "body"],
            handler: |ctx, input| {
                Box::pin(async move { out(&crate::inbound::keep(&ctx, input).await?) })
            },
        },
        ActionDef {
            name: "crm.whatsapp_thread",
            permission: "crm.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The WhatsApp thread on a lead, or on the deal that lead opened, oldest first",
            personal: &["body", "phone", "userId", "profileName"],
            handler: |ctx, input| Box::pin(async move { crate::thread::show(&ctx, input).await }),
        },
        ActionDef {
            name: "crm.whatsapp_status",
            permission: "crm.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The WhatsApp window and the old link on a lead, or on the deal that lead opened",
            personal: &["phone", "profileName"],
            handler: |ctx, input| Box::pin(async move { crate::thread::status(&ctx, input).await }),
        },
        ActionDef {
            name: "crm.whatsapp_recipient",
            permission: "crm.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Who a WhatsApp reply on a lead or its deal would go to, before it is sent",
            personal: &["to", "phone", "userId"],
            handler: |ctx, input| {
                Box::pin(async move { out(&crate::thread::recipient(&ctx, input).await?) })
            },
        },
        ActionDef {
            name: "crm.send_whatsapp",
            permission: "crm.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Send one WhatsApp reply on a lead or its deal. Only a person, and only inside 24 hours of the customer's last message",
            personal: &["text"],
            handler: |ctx, input| {
                Box::pin(async move { out(&crate::thread::send(&ctx, input).await?) })
            },
        },
    ]
}

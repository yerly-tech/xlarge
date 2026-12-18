use super::*;

fn whatsapp_signature(secret: &str, body: &[u8]) -> String {
    let mac = xlarge_platform::egress::hmac_sha256(secret.as_bytes(), body);
    let mut out = String::from("sha256=");
    for byte in mac {
        use std::fmt::Write;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

async fn whatsapp_http(
    fixture: &Fixture,
    method: &str,
    uri: &str,
    body: Option<&str>,
    signature: Option<&str>,
) -> (u16, String) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(sig) = signature {
        builder = builder.header("x-hub-signature-256", sig);
    }
    let mut request = match body {
        Some(raw) => builder
            .header("content-type", "application/json")
            .body(Body::from(raw.to_string())),
        None => builder.body(Body::empty()),
    }
    .expect("a request");
    request
        .extensions_mut()
        .insert(axum::extract::ConnectInfo(std::net::SocketAddr::from((
            [203, 0, 113, 77],
            40000,
        ))));
    let response = fixture.router().oneshot(request).await.expect("an answer");
    let status = response.status().as_u16();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("a body");
    (status, String::from_utf8_lossy(&bytes).to_string())
}

#[tokio::test]
async fn whatsapp_door_routes_a_second_company_and_keeps_newer_status() {
    let server = ready().await;
    granted(&server).await;
    let owner = server.owner().await;

    call(
        &server,
        &owner,
        "identity.add_company",
        json!({ "id": "south", "name": "South" }),
    )
    .await;

    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    for email in ["the-owner@acme.com", "south-owner@acme.com"] {
        xlarge_platform::identity::create_user(
            &handle,
            xlarge_platform::identity::NewUser {
                email: email.into(),
                name: email.into(),
                role: Role::Owner,
                password: Some("a long enough password".into()),
            },
        )
        .await
        .expect("user");
    }
    let the_first =
        xlarge_platform::identity::sign_in(&handle, "the-owner@acme.com", "a long enough password")
            .await
            .expect("the user");
    let south_first = xlarge_platform::identity::sign_in(
        &handle,
        "south-owner@acme.com",
        "a long enough password",
    )
    .await
    .expect("south user");
    xlarge_platform::identity::add_company_member(&handle, "the", &the_first.user.id)
        .await
        .expect("the member");
    xlarge_platform::identity::add_company_member(&handle, "south", &south_first.user.id)
        .await
        .expect("south member");
    let the_token =
        xlarge_platform::identity::sign_in(&handle, "the-owner@acme.com", "a long enough password")
            .await
            .expect("the sign-in")
            .token;
    let south_token = xlarge_platform::identity::sign_in(
        &handle,
        "south-owner@acme.com",
        "a long enough password",
    )
    .await
    .expect("south sign-in")
    .token;
    let south_ctx = Ctx::open(
        &server.db,
        &server.files,
        server.tenant.as_str(),
        &south_token,
    )
    .await
    .expect("south ctx");
    xlarge_module_crm::pipeline::sow(south_ctx.handle())
        .await
        .expect("south sown");

    let south_phone = "222222222222222";
    let south_secret = "south-door-app-secret";
    let south_verify = "south-door-verify-token";
    call(
        &server,
        &south_token,
        "crm.set_whatsapp",
        json!({
            "open": true,
            "publicUrl": "https://south.acme.example",
            "phoneNumberId": south_phone,
            "accessToken": "south-door-access-token",
            "appSecret": south_secret,
            "verifyToken": south_verify,
        }),
    )
    .await;

    let (status, challenge) = whatsapp_http(
        &server,
        "GET",
        &format!(
            "/api/v1/whatsapp?hub.mode=subscribe&hub.verify_token={south_verify}&hub.challenge=hello-south"
        ),
        None,
        None,
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(challenge, "hello-south");

    let inbound = format!(
        r#"{{"object":"whatsapp_business_account","entry":[{{"id":"WABA","changes":[{{"field":"messages","value":{{"messaging_product":"whatsapp","metadata":{{"display_phone_number":"15550783881","phone_number_id":"{south_phone}"}},"contacts":[{{"profile":{{"name":"South Visitor"}},"wa_id":"905551234567","user_id":"US.south"}}],"messages":[{{"from":"905551234567","from_user_id":"US.south","id":"wamid.door.south","timestamp":"1749413343","type":"text","text":{{"body":"Hello South"}}}}],"statuses":[]}}}}]}}]}}"#
    );
    let sig = whatsapp_signature(south_secret, inbound.as_bytes());
    let (status, _) = whatsapp_http(
        &server,
        "POST",
        "/api/v1/whatsapp",
        Some(&inbound),
        Some(&sig),
    )
    .await;
    assert_eq!(status, 200);

    let the_leads = call(&server, &the_token, "crm.leads", json!({ "limit": 50 })).await;
    let south_leads = call(&server, &south_token, "crm.leads", json!({ "limit": 50 })).await;
    assert_eq!(the_leads["rows"].as_array().map(Vec::len), Some(0));
    assert_eq!(south_leads["rows"].as_array().map(Vec::len), Some(1));

    // A `read` receipt followed by a late `delivered` stays `read`.
    for (state, ts) in [("read", "1718039200"), ("delivered", "1718039100")] {
        let body = format!(
            r#"{{"object":"whatsapp_business_account","entry":[{{"id":"WABA","changes":[{{"field":"messages","value":{{"messaging_product":"whatsapp","metadata":{{"display_phone_number":"15550783881","phone_number_id":"{south_phone}"}},"contacts":[],"messages":[],"statuses":[{{"id":"wamid.door.OUT","status":"{state}","timestamp":"{ts}"}}]}}}}]}}]}}"#
        );
        let sig = whatsapp_signature(south_secret, body.as_bytes());
        let (status, _) =
            whatsapp_http(&server, "POST", "/api/v1/whatsapp", Some(&body), Some(&sig)).await;
        assert_eq!(status, 200);
    }

    let kept: Vec<String> = handle
        .conn()
        .query("SELECT VALUE state FROM crm_whatsapp_receipt WHERE reply = 'wamid.door.OUT'")
        .await
        .expect("receipt query")
        .take(0)
        .expect("receipt rows");
    assert_eq!(kept, vec!["read".to_string()]);
}

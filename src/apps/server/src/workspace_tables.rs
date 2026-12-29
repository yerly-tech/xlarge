//! The tables of a build that belong to the whole workspace on purpose: every
//! company of it reads the same rows. Each line says why. The walk that holds
//! this list against the schema a workspace really has is
//! `every_table_is_a_company_s_or_the_workspace_s_on_purpose`
//! (`company_reads_walks.rs`).
//!
//! A table whose rows are one company's does not belong here. It carries the
//! company (`TAGGED` in `src/platform/src/company.rs`), or it hangs from a
//! record that does (`REACHED_THROUGH` there).

/// Why, and the tables it is said of.
pub(crate) const WORKSPACE: &[(&str, &str)] = &[
    (
        "The companies of the workspace, and who belongs to which.",
        "company company_actor company_member",
    ),
    (
        "A person signs in to the workspace, whichever of its companies they work in.",
        "api_key app_user authenticator authenticator_setup install_request join_code \
         known_device ldap_group ldap_link ldap_person ldap_secret ldap_server login_code \
         oauth_client oauth_code oauth_refresh oauth_request passkey passkey_ceremony \
         password_policy password_reset password_reset_count person_account person_oauth \
         push_auth push_secret push_subscription push_vapid second_step_invite \
         second_step_setting session signing_certificate signing_certificate_secret \
         sso_binding sso_provider sso_secret sso_spent",
    ),
    (
        "The server's own counters, keys, queues and locks. No screen lists them.",
        "audit_open calendar_cursor call_count delegation_asked door_count door_key \
         erasure_counter import_claim inbound_count job lending lending_slot lending_use \
         mail_count meaning_vector number_series owner_leaving retry_key script_claim",
    ),
    (
        "A row two writes meet on, so that one waits for the other. Its id says what they \
         meet on, a company's year or journal among them, and no person reads it.",
        "journal_watermark loyalty_present_gate payroll_year",
    ),
    (
        "The workspace's own settings, menus and words, the same for every company.",
        "activity_plan activity_plan_line activity_type approval_delegation \
         approval_policy branding chat_rule connector connector_setting custom_field \
         erasure_retention menu_choice menu_default menu_order menu_star menu_tour \
         module_note recycle_rule rule_row rule_table saved_dashboard saved_filter \
         screen_open talk_setting workspace_country workspace_setting",
    ),
    (
        "The workspace's mail servers, boxes and lists. A mail itself is its company's.",
        "mail_alias mail_box mail_box_secret mail_fetched mail_group mail_group_ban \
         mail_group_member mail_group_moderator mail_group_post mail_held mail_oauth \
         mail_secret mail_server",
    ),
    (
        "A rule, script or report somebody set up for the workspace. What it reads is \
         held to its author's or its reader's companies when it runs.",
        "alert_rule automation_action automation_rule automation_run automation_secret \
         automation_wait challenge challenge_member goal goal_award goal_badge \
         report_request report_run report_schedule score script script_run \
         script_subscription script_version webhook_delivery webhook_endpoint",
    ),
    (
        "Says something about another record, by its kind and its id. The door that shows \
         it asks that record.",
        "activity audit custom_value document_words erasure_log rating rating_invite \
         record_utm shared_link short_link talk talk_message talk_reaction talk_reader",
    ),
    (
        "Addressed to a person, or written between people, of the whole workspace.",
        "calendar_item calendar_link channel channel_member channel_message \
         channel_reaction chat chat_message chat_reader notification support_message \
         support_thread",
    ),
    (
        "The assistant's settings, and each person's own conversations with it.",
        "agent_conversation agent_incident agent_instructions agent_keeping agent_key \
         agent_memory agent_model agent_turn company_model_usage",
    ),
    (
        "What the assistant asks a person to allow. It keeps the company it was asked in, \
         and the platform shows and settles it by that company's people.",
        "proposal",
    ),
    (
        "One chart of accounts, one calendar of periods and one set of budgets for the \
         workspace. An entry in them is its company's.",
        "account analytic_account analytic_model analytic_plan \
         budget budget_key budget_line fiscal_period fiscal_period_key \
         kpi kpi_month period_exception posting_profile",
    ),
    (
        "Tax, price and payment definitions every company's documents copy from.",
        "country_exemption currency exchange_rate fiscal_position fiscal_position_account \
         fiscal_position_tax invoice_identity invoice_product_letter invoice_rounding \
         invoice_tax_group invoice_tax_policy invoice_withholding list_price payment_term \
         payment_term_line quote_template quote_template_line rate_source \
         sale_customer_level sale_partner_level sale_price_list sale_price_rule \
         supplier_price tax",
    ),
    (
        "An upgrade's own mark of how far it came.",
        "invoice_figures_backfill invoice_payee_backfill invoice_tag_backfill \
         ledger_backfill_active stock_rebuild",
    ),
    (
        "A partner is known to every company of the workspace.",
        "credit_entry credit_purchase credit_wallet invoice_partner logged_mail partner \
         partner_bank partner_merge partner_tag partner_tag_link portal_consent \
         portal_sign_up portal_sign_up_use supplier_evaluation",
    ),
    (
        "A product and its units are every company's. What one company has of it is on \
         that company's shelves.",
        "product product_attribute product_attribute_link product_attribute_value \
         product_category product_combo_choice product_combo_group product_related \
         product_tag product_tag_link product_variant stock_carrier stock_carrier_band \
         stock_item stock_kit stock_lot stock_lot_event stock_package_type \
         stock_reorder_rule stock_serial stock_storage_category uom uom_symbol_attempt \
         uom_symbol_pass",
    ),
    (
        "A person's own card, contract, pay and time. A payroll run is its company's.",
        "attendance_settings attendance_turn clock_line departments employee_hour_cost \
         employee_resume employee_skill employee_tag employee_tag_link employees \
         employees_reporting_line employees_settings employment_contract \
         employment_contract_lock expense_card expense_category handover kiosk_badge \
         leave_accrual leave_accrual_correction leave_allocation leave_balance \
         leave_request leave_type leaving_reason overtime_rule payroll_card payroll_key \
         payroll_parameter payroll_settings personnel_card personnel_school \
         position_skill positions resource_calendar resource_calendar_span resource_leave \
         roster shift skill skill_type team work_entry work_location work_location_rule \
         workplace",
    ),
    (
        "A course is every company's, and what a person learned is theirs. A test method \
         only says what a course teaches.",
        "attempt badge badge_award competence_record course course_assignment \
         course_attempt course_certificate course_enrolment course_learner \
         course_learner_code course_learner_mailed course_learner_session course_offer \
         course_payment course_progress course_revision lesson question training \
         training_record",
    ),
    (
        "The workspace has one website and one shop.",
        "block blog blog_comment blog_post blog_tag blog_tagging collect_choice \
         cookie_choice customer_reference delivery_band delivery_method forum \
         forum_answer forum_question forum_vote job_posting mail_block mail_template menu \
         page pickup_point ready_text redirect shop_cart shop_cart_line shop_category \
         shop_coupon_lock shop_extra_field shop_listing shop_order shop_order_line \
         shop_settings site site_profile site_visitor site_visitor_page subscriber \
         website_partner wish",
    ),
    (
        "The workspace signs with one key. Who may sign which kind with which meaning, and \
         a person's lock after wrong passwords, name no record. A signature is its \
         record's company's.",
        "signing_key signing_lock signing_right",
    ),
    (
        "One register for the workspace: every company works in it together.",
        "announcement announcement_read \
         appointment appointment_settings appointment_slot appointment_taker_day \
         appointment_type calendar_event calendar_invite contract \
         contract_amendment dealer dealer_brand dealer_business dealer_code dealer_key \
         dealer_lead dealer_link dealer_order dealer_price dealer_tier dealer_turn \
         dispatch document document_folder document_folder_lock document_in_folder \
         document_reading document_revision erp_import_link event event_answer event_booth \
         event_booth_booking event_booth_hold event_booth_type event_mail event_mail_sent \
         event_pass event_question event_question_answer event_registration event_session \
         event_session_attendance event_speaker event_sponsor event_ticket_key \
         event_ticket_type event_type event_type_mail event_type_question \
         event_type_ticket feedback_settings lunch_credit lunch_item \
         lunch_line lunch_menu lunch_order lunch_purse lunch_setting lunch_supplier \
         meeting meeting_action open_answer open_survey open_survey_day procedure procedure_execution \
         procedure_execution_step procedure_step sales_team sales_team_member \
         signature_request sms_message sms_opt_out \
         sms_secret sms_settings \
         subcontractor subcontractor_link suggestion survey survey_answer survey_answered \
         vehicle vehicle_contract vehicle_driver vehicle_log vehicle_model \
         vehicle_service_type visit visitors_settings",
    ),
    (
        "One set of payment providers for the workspace: one row a provider, switched on \
         for every company, with one key sealed for all of them. A payment taken through \
         one is its company's.",
        "payment_provider payment_secret",
    ),
    (
        "A card kept for the workspace: its token, which any company may charge. The \
         charge is its company's.",
        "stored_card",
    ),
    (
        "One management system for the workspace: its audits, risks, incidents, \
         inspections and recalls.",
        "annual_report audit_answer audit_finding audit_question capa capa_action \
         capa_cause capa_effectiveness capability_reading capability_study crisis_board \
         crisis_threshold emergency_contact emergency_drill emergency_plan experiment \
         experiment_factor experiment_level experiment_run inspection \
         inspection_authorisation inspection_line inspection_photo inspection_region \
         inspection_report inspection_scheme inspection_template inspection_template_item \
         internal_audit management_review management_review_action msa_reading msa_study \
         ohs_health_card ohs_incident ohs_risk ohs_risk_review ohs_settings portal_rating \
         qms_setting quality_objective quality_objective_result recall recall_finding \
         recall_notice recall_pack risk risk_review satisfaction_answer \
         satisfaction_survey",
    ),
    (
        "A definition every company copies from. What is made from it is its company's.",
        "asset_category check_point checklist_item checklist_template pos_cashier \
         pos_floor",
    ),
    (
        "Asks for goods before any company orders them. The order only says how it ended.",
        "material_request",
    ),
];

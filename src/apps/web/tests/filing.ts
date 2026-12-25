// What the tax authority asks of every invoice's file, for a walk that is
// about something else: who sells, who buys, and why a line has no VAT.

type Call = (action: string, context: Record<string, unknown>) => Promise<{ id: string; version: number }>;

/** The tax number of a customer who is issued an invoice. */
export const TAX_NUMBER = "1234567890";

export async function namesTheSeller(call: Call) {
  await call("invoice.set_identity", { legalName: "ACME", taxNumber: "1234567890" });
}

/** This customer's lines without VAT say why: 351, a sale that is no exemption. */
export async function saysWhyThereIsNoVat(call: Call, partner: string) {
  const position = await call("invoice.save_fiscal_position", { name: partner, exemptionCode: "351" });
  const now = await call("invoice.partner_fiscal", { id: partner });
  await call("invoice.set_partner_fiscal", {
    id: partner,
    version: now.version,
    fiscalPosition: position.id,
  });
}

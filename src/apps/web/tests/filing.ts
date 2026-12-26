// What the tax authority asks of every invoice's file, for a walk that is
// about something else: who sells, who buys, and why a line has no VAT.

type Call = (action: string, context: Record<string, unknown>) => Promise<{ id: string; version: number }>;

/**
 * The tax number of a customer who is issued an invoice: another one each time,
 * with its check digit. The walks share one workspace, and there a tax number
 * is one partner's.
 */
export function taxNumber(): string {
  const digits = [1 + Math.floor(Math.random() * 9)];
  while (digits.length < 9) digits.push(Math.floor(Math.random() * 10));
  const sum = digits.reduce((total, digit, at) => {
    const moved = (digit + 9 - at) % 10;
    if (moved === 0) return total;
    return total + ((moved * 2 ** (9 - at)) % 9 || 9);
  }, 0);
  return digits.join("") + ((10 - (sum % 10)) % 10);
}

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

import { render } from "@solidjs/web";
import { ReportCard, type Report } from "../src/report";

/** Mount one report the way the helper draws it, for a walk of its chips. */
export function mountReport(root: HTMLElement, report: Report): void {
  render(() => <ReportCard report={report} />, root);
}

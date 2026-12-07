import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import i18n from "@/lib/i18n";
import { CollaborationReturnBudget } from "./CollaborationReturnBudget";
import type { CollaborationReturnBudget as Budget } from "./types";

const budget: Budget = { taskId: "task", textBytes: 1200, textLimitBytes: 32768, imageReferences: 2, imageReferenceLimit: 8,
  evidenceReferences: 3, evidenceReferenceLimit: 32, deliveries: 4, truncatedDeliveries: 1, truncated: true, exhausted: false, accounting: "native" };
describe("collaboration return accounting", () => {
  it("does not invent measurements for old or unavailable snapshots", () => {
    expect(renderToStaticMarkup(<CollaborationReturnBudget />)).toBe("");
    const result = renderToStaticMarkup(<CollaborationReturnBudget budget={{ unavailable: true }} />);
    expect(result).toContain(i18n.t("collaborationBudget.unavailable"));
    expect(result).not.toContain("32768");
  });
  it("shows host totals and does not infer exhaustion from a truncated delivery", () => {
    const result = renderToStaticMarkup(<CollaborationReturnBudget budget={budget} />);
    expect(result).toContain("1200 / 32768"); expect(result).toContain("2 / 8"); expect(result).toContain("3 / 32");
    expect(result).not.toContain(i18n.t("collaborationBudget.exhausted"));
  });
  it("shows an explicit host exhaustion signal even with a few bytes left", () => {
    expect(renderToStaticMarkup(<CollaborationReturnBudget budget={{ ...budget, exhausted: true }} />)).toContain(i18n.t("collaborationBudget.exhausted"));
  });
});

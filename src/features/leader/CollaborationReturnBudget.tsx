import { useTranslation } from "react-i18next";
import type { CollaborationReturnBudget as Budget } from "./types";

/** Native accounting only: absence on an older host is not a zero measurement. */
export function CollaborationReturnBudget({ budget }: { budget?: Budget }) {
  const { t } = useTranslation();
  if (!budget) return null;
  if (budget.unavailable) return <p data-testid="collaboration-return-budget" className="mt-2 text-caption-1-medium text-text-secondary">{t("collaborationBudget.unavailable")}</p>;
  return <div data-testid="collaboration-return-budget" className="mt-2 text-caption-1-medium text-text-secondary">
    <p>{t("collaborationBudget.usage", {
      bytes: budget.textBytes, byteLimit: budget.textLimitBytes,
      images: budget.imageReferences, imageLimit: budget.imageReferenceLimit,
      evidence: budget.evidenceReferences, evidenceLimit: budget.evidenceReferenceLimit,
    })}</p>
    <p>{t("collaborationBudget.deliveries", { count: budget.deliveries, truncated: budget.truncatedDeliveries })}</p>
    {budget.exhausted && <p>{t("collaborationBudget.exhausted")}</p>}
  </div>;
}

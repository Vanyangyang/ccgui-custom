import type { LucideIcon } from "lucide-react";
import Compass from "lucide-react/dist/esm/icons/compass";
import Eye from "lucide-react/dist/esm/icons/eye";
import Flame from "lucide-react/dist/esm/icons/flame";
import Scissors from "lucide-react/dist/esm/icons/scissors";
import Wrench from "lucide-react/dist/esm/icons/wrench";
import Zap from "lucide-react/dist/esm/icons/zap";

export type AsidePersonaId =
  | "red_team"
  | "minimalist"
  | "architect"
  | "product"
  | "pragmatist"
  | "provocateur";

export interface AsidePersonaMeta {
  id: AsidePersonaId;
  labelKey: string;
  icon: LucideIcon;
}

const PERSONAS: Record<AsidePersonaId, AsidePersonaMeta> = {
  red_team: { id: "red_team", labelKey: "assistantNotices.personas.red_team", icon: Flame },
  minimalist: { id: "minimalist", labelKey: "assistantNotices.personas.minimalist", icon: Scissors },
  architect: { id: "architect", labelKey: "assistantNotices.personas.architect", icon: Compass },
  product: { id: "product", labelKey: "assistantNotices.personas.product", icon: Eye },
  pragmatist: { id: "pragmatist", labelKey: "assistantNotices.personas.pragmatist", icon: Wrench },
  provocateur: { id: "provocateur", labelKey: "assistantNotices.personas.provocateur", icon: Zap },
};

export function resolveAsidePersona(id: string | undefined | null): AsidePersonaMeta | null {
  if (!id) return null;
  return Object.prototype.hasOwnProperty.call(PERSONAS, id)
    ? PERSONAS[id as AsidePersonaId]
    : null;
}

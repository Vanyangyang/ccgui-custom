import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button, Dialog, DialogTrigger, Popover } from "react-aria-components";
import { useDismissOnOutsidePress, useTriggerToggle } from "@/utils/use-dismiss-on-outside-press";
import { averageTps, generationTps, type ThroughputState } from "../throughput";

/** Report-driven, session-scoped measurement; no polling or stream subscription. */
export function ThroughputStatus({ throughput }: { throughput: ThroughputState | null | undefined }) {
  const { t, i18n } = useTranslation();
  const [open, setOpen] = useState(false);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const popoverRef = useRef<HTMLElement>(null);
  useDismissOnOutsidePress(open, () => setOpen(false), [triggerRef, popoverRef]);
  const allowOpenChange = useTriggerToggle(open, triggerRef);
  const sample = throughput?.sample;
  const average = averageTps(sample);
  const generation = generationTps(sample);
  const number = (value: number | null) => value === null ? "—" : new Intl.NumberFormat(i18n.language, { maximumFractionDigits: 1 }).format(value);
  const label = t("chat.throughputAverage", { value: number(average) });
  const status = sample?.status === "partial" ? "partial" : !sample || average === null ? "missing" : sample.status;
  const generationReason = sample?.generationReason ?? "insufficient_timing";

  return <DialogTrigger isOpen={open} onOpenChange={next => { if (allowOpenChange(next)) setOpen(next); }}>
    <Button
      ref={triggerRef}
      aria-label={`${label} · ${t(`chat.throughputStatus.${status}`)} · ${t("chat.throughputAverageHint")}`}
      className="flex min-w-0 max-w-full cursor-pointer flex-wrap items-center rounded-full px-1.5 py-1 text-caption-1-regular tabular-nums text-text-tertiary outline-none transition-colors duration-150 hover:bg-background-tertiary-default focus-visible:ring-2 focus-visible:ring-border-focus-ring motion-reduce:transition-none"
    >
      <span title={t("chat.throughputAverageHint")} className="whitespace-nowrap">{label}</span>
    </Button>
    <Popover ref={popoverRef} isNonModal placement="top end" offset={8}
      className="w-80 max-w-[calc(100vw-2rem)] origin-bottom-right rounded-xl border border-border-button-default bg-background-primary-default p-3 shadow-dropdown outline-none transition duration-150 ease-out data-[entering]:scale-95 data-[entering]:opacity-0 data-[exiting]:scale-95 data-[exiting]:opacity-0 motion-reduce:transition-none">
      <Dialog aria-label={t("chat.throughputDetails")} className="flex flex-col gap-3 outline-none">
        <div className="flex flex-col gap-2 text-caption-1-regular">
          <dl className="flex flex-wrap items-start justify-between gap-x-3">
            <dt className="text-text-secondary">{t("chat.throughputAverageTitle")}</dt>
            <dd className="tabular-nums text-text-secondary">{number(average)}</dd>
          </dl>
          <p className="text-text-secondary">{t("chat.throughputAverageHint")}</p>
          <dl className="flex flex-wrap items-start justify-between gap-x-3">
            <dt className="text-text-secondary">{t("chat.throughputGenerationTitle")}</dt>
            <dd className="tabular-nums text-text-secondary">{number(generation)}</dd>
          </dl>
          <p className="text-text-secondary">{t("chat.throughputGenerationHint")}</p>
        </div>
        <div className="flex flex-col gap-1 border-t border-border-button-default pt-2 text-caption-1-regular text-text-secondary">
          <p>{t(`chat.throughputStatus.${status}`)}</p>
          {generation === null && <p>{t(`chat.throughputReason.${status === "partial" ? "partial" : !sample ? "missing" : generationReason}`)}</p>}
          {sample && <p>{t("chat.throughputSource", { source: t(`chat.throughputSources.${sample.source}`) })}</p>}
          <p>{t("chat.throughputHistoryHint")}</p>
        </div>
      </Dialog>
    </Popover>
  </DialogTrigger>;
}

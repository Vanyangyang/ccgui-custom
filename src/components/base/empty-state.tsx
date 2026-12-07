import { forwardRef, type HTMLAttributes } from "react";
import Loader2 from "lucide-react/dist/esm/icons/loader-2";
import { cx } from "@/utils/cx";

export interface CenteredSpinnerProps extends HTMLAttributes<HTMLDivElement> {}

/** Full-area loading state: a spinning loader centered in the flex parent. */
export const CenteredSpinner = forwardRef<HTMLDivElement, CenteredSpinnerProps>(
  function CenteredSpinner({ className, ...props }, ref) {
    return (
      <div
        ref={ref}
        className={cx("flex flex-1 items-center justify-center text-text-tertiary", className)}
        {...props}
      >
        <Loader2 className="size-5 animate-spin" aria-hidden />
      </div>
    );
  },
);
CenteredSpinner.displayName = "CenteredSpinner";

export interface EmptyStateProps extends HTMLAttributes<HTMLDivElement> {}

/**
 * Full-area placeholder for a panel with nothing to show: content centered
 * in the flex parent, tertiary text color. Extra classes (padding, flex-col
 * for stacked messages) come in via `className`.
 */
export const EmptyState = forwardRef<HTMLDivElement, EmptyStateProps>(
  function EmptyState({ className, ...props }, ref) {
    return (
      <div
        ref={ref}
        className={cx("flex flex-1 items-center justify-center text-text-tertiary", className)}
        {...props}
      />
    );
  },
);
EmptyState.displayName = "EmptyState";

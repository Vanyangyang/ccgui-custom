"use client";

import { forwardRef, type ReactNode } from "react";
import type { TextProps as AriaTextProps } from "react-aria-components";
import { Text as AriaText } from "react-aria-components";
import { cx } from "@/utils/cx";

/**
 * Caption text rendered below a field. Wraps `react-aria-components`' Text
 * so the parent `TextField` automatically wires `aria-describedby` (when
 * `slot="description"`) or `aria-errormessage` (when `slot="errorMessage"`).
 *
 * Visuals come from Figma:
 *   - Inter Medium 12/16, letter-spacing 0.15px
 *   - color text/secondary (default) or text/error-primary (invalid)
 *   - 1px top padding to align with the field's bottom edge
 */

export interface HintTextProps extends Omit<AriaTextProps, "ref"> {
  children: ReactNode;
  isInvalid?: boolean;
}

export const HintText = forwardRef<HTMLElement, HintTextProps>(function HintText(
  { isInvalid = false, className, ...props },
  ref,
) {
  return (
    <AriaText
      ref={ref}
      slot={isInvalid ? "errorMessage" : "description"}
      {...props}
      className={cx(
        "pt-px text-caption-1-medium text-text-secondary",
        isInvalid && "text-text-error-primary",
        className,
      )}
    />
  );
});
HintText.displayName = "HintText";

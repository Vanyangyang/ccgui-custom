import { act, createRef } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import "@/lib/i18n";
import { Button } from "../buttons/button";
import { CloseButton } from "../buttons/close-button";
import { IconButton } from "../buttons/icon-button";
import { Checkbox } from "../checkbox/checkbox";
import { CenteredSpinner, EmptyState } from "../empty-state";
import { Select, SelectItem } from "../select/select";
import { Switch } from "../switch/switch";
import { PillTabList } from "../tabs/pill-tab";
import { HintText } from "./hint-text";
import { Input, TextField } from "./input";
import { Label } from "./label";
import { TextArea } from "./textarea";
import Check from "lucide-react/dist/esm/icons/check";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

describe("Input password reveal", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
  });

  it("reveals the value when the eye is pressed", async () => {
    await act(async () => {
      root.render(<Input label="token" type="password" value="secret" onChange={() => {}} />);
    });
    const input = container.querySelector("input")!;
    expect(input.type).toBe("password");
    const eye = [...container.querySelectorAll("button")].find(
      (b) => b.getAttribute("aria-label") === "显示明文",
    );
    expect(eye).toBeTruthy();
    await act(async () => {
      // jsdom has no PointerEvent constructor; the handler only reads the type.
      eye!.dispatchEvent(new Event("pointerdown", { bubbles: true }));
    });
    expect(input.type).toBe("text");
    expect(
      [...container.querySelectorAll("button")].some(
        (b) => b.getAttribute("aria-label") === "隐藏明文",
      ),
    ).toBe(true);
  });

  it("forwards DOM refs in React 18 for base form and action primitives", async () => {
    const originalResizeObserver = globalThis.ResizeObserver;
    if (typeof globalThis.ResizeObserver === "undefined") {
      globalThis.ResizeObserver = class {
        observe() {}
        unobserve() {}
        disconnect() {}
      } as unknown as typeof ResizeObserver;
    }

    const inputRef = createRef<HTMLInputElement>();
    const textareaRef = createRef<HTMLTextAreaElement>();
    const buttonRef = createRef<HTMLButtonElement>();
    const closeBtnRef = createRef<HTMLButtonElement>();
    const iconBtnRef = createRef<HTMLButtonElement>();
    const checkboxRef = createRef<HTMLLabelElement>();
    const switchRef = createRef<HTMLLabelElement>();
    const tabsRef = createRef<HTMLDivElement>();
    const emptyRef = createRef<HTMLDivElement>();
    const spinnerRef = createRef<HTMLDivElement>();
    const labelRef = createRef<HTMLLabelElement>();
    const hintRef = createRef<HTMLElement>();
    const selectRef = createRef<HTMLDivElement>();

    try {
      await act(async () => {
        root.render(
          <div>
            <Input ref={inputRef} label="name" value="" onChange={() => {}} />
            <TextArea ref={textareaRef} label="notes" value="" onChange={() => {}} />
            <Button ref={buttonRef}>Save</Button>
            <CloseButton ref={closeBtnRef} aria-label="Close" />
            <IconButton ref={iconBtnRef} icon={Check} aria-label="Confirm" />
            <Checkbox ref={checkboxRef}>Accept</Checkbox>
            <Switch ref={switchRef}>Enable</Switch>
            <PillTabList ref={tabsRef} />
            <EmptyState ref={emptyRef} />
            <CenteredSpinner ref={spinnerRef} />
            <TextField>
              <Label ref={labelRef}>Field</Label>
              <HintText ref={hintRef}>Details</HintText>
            </TextField>
            <Select ref={selectRef} aria-label="Choice">
              <SelectItem id="a">A</SelectItem>
            </Select>
          </div>,
        );
      });

      expect(inputRef.current).toBeInstanceOf(HTMLInputElement);
      expect(textareaRef.current).toBeInstanceOf(HTMLTextAreaElement);
      expect(buttonRef.current).toBeInstanceOf(HTMLButtonElement);
      expect(closeBtnRef.current).toBeInstanceOf(HTMLButtonElement);
      expect(iconBtnRef.current).toBeInstanceOf(HTMLButtonElement);
      expect(checkboxRef.current).toBeInstanceOf(HTMLLabelElement);
      expect(switchRef.current).toBeInstanceOf(HTMLLabelElement);
      expect(tabsRef.current).toBeInstanceOf(HTMLDivElement);
      expect(emptyRef.current).toBeInstanceOf(HTMLDivElement);
      expect(spinnerRef.current).toBeInstanceOf(HTMLDivElement);
      expect(labelRef.current).toBeInstanceOf(HTMLLabelElement);
      expect(hintRef.current).toBeInstanceOf(HTMLElement);
      expect(selectRef.current).toBeInstanceOf(HTMLDivElement);
    } finally {
      globalThis.ResizeObserver = originalResizeObserver;
    }
  });
});

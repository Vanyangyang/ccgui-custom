// @vitest-environment node
import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import ts from "typescript";
import { describe, expect, it } from "vitest";
import { cx, TEXT_STYLE_SUFFIXES } from "@/utils/cx";

const SOURCE = /\.(ts|tsx)$/;
const TEST = /\.(test|spec)\.(ts|tsx)$/;

function walkFiles(dir: string, predicate: (rel: string) => boolean): string[] {
  const out: string[] = [];
  for (const entry of readdirSync(dir, { recursive: true, encoding: "utf8" })) {
    const rel = entry.replace(/\\/g, "/");
    if (predicate(rel)) out.push(rel);
  }
  return out.sort();
}

describe("UI static contract", () => {
  it("forbids barrel value imports from lucide-react in production code", () => {
    const srcRoot = path.resolve("src");
    const files = walkFiles(srcRoot, (rel) => SOURCE.test(rel) && !TEST.test(rel));
    const violations: string[] = [];

    for (const rel of files) {
      const fullPath = path.join(srcRoot, rel);
      const source = readFileSync(fullPath, "utf8");
      if (!source.includes("lucide-react")) continue;
      const sf = ts.createSourceFile(
        fullPath,
        source,
        ts.ScriptTarget.Latest,
        true,
        rel.endsWith(".tsx") ? ts.ScriptKind.TSX : ts.ScriptKind.TS,
      );
      for (const stmt of sf.statements) {
        if (!ts.isImportDeclaration(stmt)) continue;
        if (!ts.isStringLiteral(stmt.moduleSpecifier) || stmt.moduleSpecifier.text !== "lucide-react") continue;
        const clause = stmt.importClause;
        if (!clause || clause.isTypeOnly) continue;
        // Allow named imports where every specifier is explicitly `type`.
        const hasValueBinding =
          Boolean(clause.name) ||
          (clause.namedBindings && ts.isNamespaceImport(clause.namedBindings)) ||
          (clause.namedBindings &&
            ts.isNamedImports(clause.namedBindings) &&
            clause.namedBindings.elements.some((el) => !el.isTypeOnly));
        if (!hasValueBinding) continue;
        const line = sf.getLineAndCharacterOfPosition(stmt.getStart(sf)).line + 1;
        violations.push(`src/${rel}:${line}`);
      }
    }

    expect(
      violations,
      '请改用按需图标导入 `import Icon from "lucide-react/dist/esm/icons/<kebab-name>"`，禁止整包导入 `lucide-react`',
    ).toEqual([]);
  });

  it("keeps typography.css @theme --text-* tokens and cx.ts font-size registry in sync", () => {
    const css = readFileSync(path.resolve("src/styles/typography.css"), "utf8");
    const cssStyles = [
      ...new Set(
        [...css.matchAll(/--text-([a-z0-9-]+):/g)]
          .map((m) => m[1])
          .filter((name) => !name.includes("--")),
      ),
    ].sort();
    const cxStyles = [...TEXT_STYLE_SUFFIXES].sort();

    expect(cssStyles.length).toBeGreaterThan(0);
    expect(
      cxStyles,
      "src/styles/typography.css 与 src/utils/cx.ts 的 TEXT_STYLE_SUFFIXES 不同步，会导致 tailwind-merge 误吞字号类",
    ).toEqual(cssStyles);

    // Behavioral smoke check: cx must treat typography utilities as font-size, not text-color.
    for (const style of cssStyles) {
      const merged = cx(`text-${style}`, "text-text-primary");
      expect(merged.split(/\s+/)).toEqual(expect.arrayContaining([`text-${style}`, "text-text-primary"]));
    }
  });

  it("forbids React 19 style bare ref props on non-forwardRef components in src/components/base", () => {
    // Project runs React 18: declaring `ref?: Ref<...>` on a plain function
    // component's Props or destructuring `ref` from props silently drops refs at runtime.
    const baseRoot = path.resolve("src/components/base");
    const files = walkFiles(baseRoot, (rel) => rel.endsWith(".tsx") && !TEST.test(rel));
    const violations: string[] = [];

    for (const rel of files) {
      const fullPath = path.join(baseRoot, rel);
      const source = readFileSync(fullPath, "utf8");
      const sf = ts.createSourceFile(fullPath, source, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX);
      const lineOf = (pos: number) => sf.getLineAndCharacterOfPosition(pos).line + 1;

      for (const stmt of sf.statements) {
        if (ts.isInterfaceDeclaration(stmt) && /Props$/.test(stmt.name.text)) {
          for (const member of stmt.members) {
            if (ts.isPropertySignature(member) && member.name.getText(sf) === "ref") {
              violations.push(
                `src/components/base/${rel}:${lineOf(member.getStart(sf))} ${stmt.name.text} declares bare ref prop`,
              );
            }
          }
        }
        if (ts.isFunctionDeclaration(stmt) && stmt.name && /^[A-Z]/.test(stmt.name.text)) {
          const firstParam = stmt.parameters[0];
          if (firstParam && ts.isObjectBindingPattern(firstParam.name)) {
            const hasRefProp = firstParam.name.elements.some((el) => {
              const propName = el.propertyName ? el.propertyName.getText(sf) : el.name.getText(sf);
              return propName === "ref";
            });
            if (hasRefProp) {
              violations.push(
                `src/components/base/${rel}:${lineOf(firstParam.getStart(sf))} function ${stmt.name.text} destructures ref without forwardRef`,
              );
            }
          }
        }
      }
    }

    expect(
      violations,
      "React 18 下组件透传 ref 必须使用 forwardRef，不得在 Props 接口或普通函数组件参数中裸声明 ref",
    ).toEqual([]);
  });
});

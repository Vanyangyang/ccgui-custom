import { PillTab, PillTabList } from "@/components/base/tabs/pill-tab";
import { pluginPanelTabIcon } from "@/features/plugins/hub/PluginPanelTabIcon";
import { resolveActivePanelTab, useSortedPanelTabs } from "./use-panel-tabs";

/** Switch between files, changes, and plugin views within the side panel. */
export function ChatPanelHeader({
  panelTab,
  onPanelTabChange,
}: {
  panelTab: string;
  onPanelTabChange: (tab: string) => void;
}) {
  // Builtin tabs (files/changes) register at module scope in ./panel-tabs;
  // plugin tabs arrive via ctx.ui.registerPanelTab (plan §4.2 #4).
  const panelTabs = useSortedPanelTabs();
  // Persisted tab may point at an unloaded plugin tab; fall back to the
  // first tab (read-side only, see resolveActivePanelTab).
  const activeTab = resolveActivePanelTab(panelTabs, panelTab);
  return (
    <div className="scrollbar-none flex h-10 shrink-0 items-center overflow-x-auto border-b border-separator-border px-3">
      <PillTabList>
        {panelTabs.map((tab) => {
          // Builtin pills have labels. Plugin labels are available on hover
          // and to assistive tech, without taking space in the panel header.
          const isPluginTab = tab.id.startsWith("plugin:");
          return (
            <PillTab
              key={tab.id}
              icon={isPluginTab ? pluginPanelTabIcon(tab) : tab.icon}
              isSelected={activeTab === tab.id}
              onSelect={() => onPanelTabChange(tab.id)}
              title={isPluginTab ? tab.label() : undefined}
            >
              {isPluginTab ? undefined : tab.label()}
            </PillTab>
          );
        })}
      </PillTabList>
    </div>
  );
}

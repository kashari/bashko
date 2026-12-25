import type { ComponentType } from "react";
import { notifyEach } from "@/platform/listeners";

/**
 * A view in the Services tool window (IDEA's Services: Docker, HTTP requests,
 * database consoles…), one header tab each.
 */
export interface ServiceViewContribution {
  id: string;
  title: string;
  icon: string;
  /** Tab order; lower first. */
  order?: number;
  component: ComponentType;
  /** Extra Services header controls while this view is selected. */
  headerActions?: ComponentType;
  /** Listed only once shown with `showServiceView` (a request ran…), like `stripe: "onUse"`. */
  onUse?: boolean;
}

const endpointListeners = new Set<() => void>();
export function onEndpointsChanged(listener: () => void): () => void {
  endpointListeners.add(listener);
  return () => {
    endpointListeners.delete(listener);
  };
}
/** Endpoints a provider reports may have changed: `onEndpointsChanged` listeners ask again. */
export function endpointsChanged() {
  notifyEach(endpointListeners, (listener) => listener(), "endpoints changed");
}

const runConfigurationsListeners = new Set<() => void>();
/** A plugin's dynamic run configurations changed: `onRunConfigurationsChanged` listeners reload. */
export function runConfigurationsChanged() {
  notifyEach(runConfigurationsListeners, (listener) => listener(), "run configurations changed");
}

import type { CreateAccountRequest } from "@bindings/CreateAccountRequest";
import type { ModelSelection } from "@bindings/ModelSelection";
import type { UpdateAccountRequest } from "@bindings/UpdateAccountRequest";
import { api } from "../api";

export const createServiceAccount = (body: CreateAccountRequest) => api.createAccount(body);
export const loginServiceAccount = (id: string) => api.login(id);
export const updateServiceAccount = (id: string, body: UpdateAccountRequest) => api.updateAccount(id, body);
export const selfCheckServiceAccount = (id: string) => api.selfCheckAccount(id);
export const rearmServiceAccount = (id: string) => api.rearmAccount(id);
export const deleteServiceAccount = (id: string) => api.deleteAccount(id);
export const installVendorPlugin = (plugin: string) => api.installPlugin(plugin);
export const upgradeVendorPlugin = (plugin: string) => api.upgradePlugin(plugin);
export const setVendorPluginModels = (plugin: string, selection: ModelSelection) => api.setPluginModels(plugin, selection);
export const selfCheckVendorPlugin = (plugin: string) => api.selfCheckPlugin(plugin);
export const refreshVendorPlugins = () => api.refreshPlugins();

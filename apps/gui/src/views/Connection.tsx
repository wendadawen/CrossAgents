import { ConnectionPage as ConnectionFeaturePage } from "../features/connection";
export const ConnectionPage = () => <ConnectionFeaturePage client={window.crossagents?.remoteClient} />;

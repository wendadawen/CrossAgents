import type { CSSProperties } from "react";
import {
  Activity,
  Archive,
  ArchiveRestore,
  ArrowLeft,
  ArrowRight,
  ArrowUp,
  Brain,
  ChartNoAxesColumn,
  Check,
  ChevronDown,
  ChevronRight,
  CircleUserRound,
  Columns2,
  Copy,
  Crown,
  ExternalLink,
  FileDiff,
  Folder,
  GitBranch,
  Globe,
  Info,
  ListChecks,
  Menu,
  MessageCircle,
  Minimize2,
  Monitor,
  Network,
  PanelLeft,
  PanelRight,
  Paperclip,
  Pin,
  Plus,
  Quote,
  Rocket,
  RotateCw,
  Search,
  Settings,
  Shield,
  SlidersHorizontal,
  Square,
  Terminal,
  UserPlus,
  Users,
  X,
  type LucideIcon,
} from "lucide-react";
import type { Agent } from "@bindings/Agent";
import { vendorName, vendorOf } from "../lib/brands";
import { modelFamily } from "../lib/modelFamily";
import { prettyModel } from "../lib/models";
import { agentTone } from "../lib/status";
import { colorOf, displayName } from "../lib/text";
import { MODEL_ICONS, VENDOR_ICONS, type BrandIcon } from "../modelIcons";

const ICONS = {
  plus: Plus,
  send: ArrowUp,
  back: ArrowLeft,
  forward: ArrowRight,
  sidebar: PanelLeft,
  stop: Square,
  chart: ChartNoAxesColumn,
  team: Users,
  close: X,
  branch: GitBranch,
  folder: Folder,
  search: Search,
  chevron: ChevronDown,
  chevronRight: ChevronRight,
  pin: Pin,
  beside: Columns2,
  panel: PanelRight,
  diff: FileDiff,
  tasks: ListChecks,
  menu: Menu,
  events: Activity,
  copy: Copy,
  settings: Settings,
  shield: Shield,
  info: Info,
  sliders: SlidersHorizontal,
  check: Check,
  chat: MessageCircle,
  brain: Brain,
  archive: Archive,
  shrink: Minimize2,
  terminal: Terminal,
  restore: ArchiveRestore,
  account: CircleUserRound,
  addMate: UserPlus,
  planner: Crown,
  rocket: Rocket,
  open: ExternalLink,
  attach: Paperclip,
  device: Monitor,
  connection: Network,
  globe: Globe,
  reload: RotateCw,
  quote: Quote,
} satisfies Record<string, LucideIcon>;

export type IconName = keyof typeof ICONS;

/** Line icons (lucide), one size and stroke everywhere; bundled, as the CSP allows only local resources. */
export function Icon({ name, size = 16 }: { name: IconName; size?: number }) {
  const Glyph = ICONS[name];
  return <Glyph size={size} strokeWidth={1.75} absoluteStrokeWidth aria-hidden="true" className="icon" />;
}

/** CrossAgents brand mark (docs/brand/crossagents-mark.svg): interlocking chevrons beneath a diamond crown. */
export function BrandMark({ size = 22 }: { size?: number }) {
  return (
    <svg className="brand-mark" width={size} height={size} viewBox="0 0 64 64" aria-hidden="true">
      <polygon points="32,4 41,13 32,22 23,13" fill="currentColor" />
      <polygon points="20,16 29,25 15,39 26,50 18,58 2,42 2,34" fill="currentColor" />
      <polygon points="44,16 62,34 62,42 46,58 38,50 49,39 35,25" fill="currentColor" opacity="0.68" />
    </svg>
  );
}

/** An official mark: as an image, or as a mask over the text colour when it is one-colour. */
function BrandImage({ icon, size, className = "" }: { icon: BrandIcon; size: number; className?: string }) {
  if (icon.mono) {
    const mask = `url("${icon.src}")`;
    const maskStyle: CSSProperties = { width: size, height: size, maskImage: mask, WebkitMaskImage: mask };
    return <span className={`brand-mono ${className}`} style={maskStyle} aria-hidden="true" />;
  }
  return <img className={className} src={icon.src} width={size} height={size} alt="" aria-hidden="true" draggable={false} />;
}

/** The vendor's official mark, or a ring for a plugin we have none for. */
export function VendorMark({ plugin, size = 12 }: { plugin: string; size?: number }) {
  const vendor = vendorOf(plugin);
  const icon = VENDOR_ICONS[vendor];
  if (icon) return <BrandImage icon={icon} size={size} className={`vendor-mark ${vendor}`} />;
  return (
    <svg className="vendor-mark other" width={size} height={size} viewBox="0 0 16 16" aria-hidden="true">
      <circle cx="8" cy="8" r="5.5" fill="none" stroke="currentColor" strokeWidth="1.5" />
    </svg>
  );
}

/** The mark of the model behind a session; the vendor's when the model's family is not known. */
export function ModelMark({ plugin, model, size = 13 }: { plugin: string; model?: string | null; size?: number }) {
  const family = modelFamily(plugin, model);
  const icon = family && MODEL_ICONS[family.key];
  return (
    <span className="model-mark" title={[family?.name ?? vendorName(plugin), model].filter(Boolean).join(" · ")}>
      {icon ? <BrandImage icon={icon} size={size} /> : <VendorMark plugin={plugin} size={size} />}
    </span>
  );
}

/** A family's mark where the family itself is known (a settings group head); a ring when it has none. */
export function FamilyMark({ familyKey, size = 14 }: { familyKey: string; size?: number }) {
  const icon = MODEL_ICONS[familyKey];
  if (icon) return <BrandImage icon={icon} size={size} className="family-mark" />;
  return <VendorMark plugin="" size={size} />;
}

/** Who runs an agent: the vendor's mark, vendor name, and pretty model name. */
export function Vendor({ plugin, model, title }: { plugin: string; model?: string | null; title?: string }) {
  const vendor = vendorName(plugin);
  const modelLabel = model ? prettyModel(model) : null;
  return (
    <span className="vendor" title={title ?? `${vendor}${model ? " · " + model : ""}`}>
      <VendorMark plugin={plugin} />
      <span className="vendor-label">{vendor}</span>
      {modelLabel && modelLabel.toLowerCase() !== vendor.toLowerCase() && (
        <>
          <span className="sep" aria-hidden="true">·</span>
          <span className="model">{modelLabel}</span>
        </>
      )}
    </span>
  );
}

/**
 * The agent's face: its emoji or initials on its colour (or its vendor mark when `showVendor`
 * is true for solo chats). With `status`, a small dot at the corner says whether it is working.
 */
export function Avatar({
  agent,
  size = 20,
  status = false,
  showVendor = false,
}: {
  agent: Agent;
  size?: number;
  status?: boolean;
  showVendor?: boolean;
}) {
  const avatar = agent.profile?.avatar;
  const text = avatar || Array.from(displayName(agent))[0]?.toUpperCase() || "?";
  const emoji = !!avatar && /\p{Extended_Pictographic}/u.test(avatar);
  const tone = agentTone(agent.status);
  const vendor = !avatar && showVendor;
  const avatarStyle: CSSProperties = {
    width: size,
    height: size,
    fontSize: Math.round(size * (emoji ? 0.6 : text.length > 1 ? 0.4 : 0.5)),
  };
  return (
    <span
      className={vendor ? "avatar chat-avatar" : `avatar av-${colorOf(agent)} ${emoji ? "emoji" : ""}`}
      style={avatarStyle}
      aria-hidden="true"
    >
      {vendor ? <VendorMark plugin={agent.plugin} size={Math.round(size * 0.6)} /> : text}
      {status && tone.color !== "off" && <span className={`presence ${tone.color} ${tone.live ? "live" : ""}`} />}
    </span>
  );
}

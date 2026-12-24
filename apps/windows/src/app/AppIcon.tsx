import type { ReactNode } from 'react';
import {
  Calendar,
  ChevronDown,
  Clock,
  MessageSquare,
  Mic,
  Monitor,
  Settings as SettingsIcon,
  Share2,
  ShieldCheck,
  Smartphone,
} from 'lucide-react';

function BrandWeaveEmblem() {
  return (
    <svg
      viewBox="0 0 128 128"
      width={22}
      height={22}
      className="brand-porcelain-emblem"
      fill="none"
      aria-hidden="true"
    >
      <defs>
        <linearGradient id="mw-porcelain-bg" x1="16" y1="8" x2="112" y2="120" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#FFFFFF" />
          <stop offset="65%" stopColor="#F4F7FC" />
          <stop offset="100%" stopColor="#E7EEF8" />
        </linearGradient>
      </defs>
      <rect x="4" y="4" width="120" height="120" rx="28" fill="url(#mw-porcelain-bg)" stroke="#CBD5E1" strokeOpacity="0.82" strokeWidth="2.5" />
      <g stroke="#2F5278" strokeWidth="8.8" strokeLinecap="butt">
        <line x1="36.64" y1="21.44" x2="103.52" y2="88.32" />
        <line x1="21.44" y1="36.64" x2="88.32" y2="103.52" />
        <line x1="21.44" y1="67.04" x2="60.96" y2="106.56" />
        <line x1="67.04" y1="21.44" x2="106.56" y2="60.96" />
        <line x1="91.36" y1="21.44" x2="24.48" y2="88.32" />
        <line x1="106.56" y1="36.64" x2="39.68" y2="103.52" />
        <line x1="106.56" y1="67.04" x2="67.04" y2="106.56" />
        <line x1="60.96" y1="21.44" x2="21.44" y2="60.96" />
      </g>
    </svg>
  );
}

export function AppIcon({ name }: { name: string }) {
  const props = { size: 16, strokeWidth: 1.65, 'aria-hidden': true as const };
  const icons: Record<string, ReactNode> = {
    timeline: <Clock {...props} />,
    chat: <MessageSquare {...props} />,
    graph: <Share2 {...props} />,
    gear: <SettingsIcon {...props} />,
    microphone: <Mic {...props} />,
    screen: <Monitor {...props} />,
    phone: <Smartphone {...props} />,
    shield: <ShieldCheck {...props} />,
    calendar: <Calendar {...props} />,
    chevronDown: <ChevronDown {...props} size={14} />,
    weaveEmblem: <BrandWeaveEmblem />,
  };
  return <>{icons[name] ?? null}</>;
}

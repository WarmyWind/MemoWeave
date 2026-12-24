import type { ReactNode } from 'react';
import {
  Calendar,
  ChevronDown,
  Clock,
  FileText,
  MessageSquare,
  Mic,
  Monitor,
  Settings as SettingsIcon,
  Share2,
  ShieldCheck,
  Smartphone,
} from 'lucide-react';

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
    weaveEmblem: <FileText {...props} size={20} />,
  };
  return <>{icons[name] ?? null}</>;
}

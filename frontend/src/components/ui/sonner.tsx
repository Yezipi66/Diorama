import {
  CircleCheckIcon,
  InfoIcon,
  Loader2Icon,
  OctagonXIcon,
  TriangleAlertIcon,
} from "lucide-react"
import { Toaster as Sonner, type ToasterProps } from "sonner"
import { useAppearancePrefs } from "../../layout/appearancePrefs"
import { useMediaQuery } from "../../layout/useMediaQuery"
import { PHONE_BREAKPOINT } from "../../layout/ThreeColumn"

const Toaster = ({ ...props }: ToasterProps) => {
  const { prefs } = useAppearancePrefs()
  // 手机布局底部是输入框和「角色栏 / 待处理栏」：提示从底部弹出会把这两样
  // 盖住好几秒。手机上改从顶部（标题栏下面）出来。
  const phone = useMediaQuery(`(max-width: ${PHONE_BREAKPOINT - 1}px)`)

  return (
    <Sonner
      theme={prefs.theme}
      className="toaster group"
      position={phone ? "top-center" : undefined}
      mobileOffset={phone ? { top: "calc(var(--safe-top) + 44px)" } : undefined}
      icons={{
        success: <CircleCheckIcon className="size-4" />,
        info: <InfoIcon className="size-4" />,
        warning: <TriangleAlertIcon className="size-4" />,
        error: <OctagonXIcon className="size-4" />,
        loading: <Loader2Icon className="size-4 animate-spin" />,
      }}
      style={
        {
          "--normal-bg": "var(--popover)",
          "--normal-text": "var(--popover-foreground)",
          "--normal-border": "var(--border)",
          "--border-radius": "var(--radius)",
        } as React.CSSProperties
      }
      {...props}
    />
  )
}

export { Toaster }

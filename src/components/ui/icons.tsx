import type { JSX } from 'solid-js'

type IconProps = {
  size?: number
  class?: string
  /** Stroke weight of the drawn geometry. The set's default is 1.5. */
  strokeWidth?: number
  'aria-hidden'?: boolean | 'true'
}

function Svg(props: IconProps & { children: JSX.Element }) {
  return (
    <svg
      xmlns="http://www.w3.org/2000/svg"
      fill="none"
      viewBox="0 0 24 24"
      stroke-width={props.strokeWidth ?? 1.5}
      stroke="currentColor"
      width={props.size}
      height={props.size}
      class={props.class}
      aria-hidden={props['aria-hidden']}
    >
      {props.children}
    </svg>
  )
}

export function MagnifyingGlass(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class} aria-hidden={props['aria-hidden']}>
      <path
        stroke-linecap="round"
        stroke-linejoin="round"
        d="M21 21l-5.197-5.197m0 0A7.5 7.5 0 105.196 5.196a7.5 7.5 0 0010.607 10.607z"
      />
    </Svg>
  )
}

export function Folder(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class} aria-hidden={props['aria-hidden']}>
      <path
        stroke-linecap="round"
        stroke-linejoin="round"
        d="M2.25 12.75V12A2.25 2.25 0 014.5 9.75h15A2.25 2.25 0 0121.75 12v.75m-8.69-6.44l-2.12-2.12a1.5 1.5 0 00-1.061-.44H4.5A2.25 2.25 0 002.25 6v12a2.25 2.25 0 002.25 2.25h15A2.25 2.25 0 0021.75 18V9a2.25 2.25 0 00-2.25-2.25h-5.379a1.5 1.5 0 01-1.06-.44z"
      />
    </Svg>
  )
}

export function FolderOpen(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class} aria-hidden={props['aria-hidden']}>
      <path
        stroke-linecap="round"
        stroke-linejoin="round"
        d="M3.75 9.776c.112-.017.227-.026.344-.026h15.812c.117 0 .232.009.344.026m-16.5 0a2.25 2.25 0 00-1.883 2.542l.857 6a2.25 2.25 0 002.227 1.932H19.05a2.25 2.25 0 002.227-1.932l.857-6a2.25 2.25 0 00-1.883-2.542m-16.5 0V6A2.25 2.25 0 016 3.75h3.879a1.5 1.5 0 011.06.44l2.122 2.12a1.5 1.5 0 001.06.44H18A2.25 2.25 0 0120.25 9v.776"
      />
    </Svg>
  )
}

export function ChevronDown(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class} aria-hidden={props['aria-hidden']}>
      <path stroke-linecap="round" stroke-linejoin="round" d="M19.5 8.25l-7.5 7.5-7.5-7.5" />
    </Svg>
  )
}

export function ChevronUp(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class} aria-hidden={props['aria-hidden']}>
      <path stroke-linecap="round" stroke-linejoin="round" d="M4.5 15.75l7.5-7.5 7.5 7.5" />
    </Svg>
  )
}

export function ChevronLeft(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class} aria-hidden={props['aria-hidden']}>
      <path stroke-linecap="round" stroke-linejoin="round" d="M15.75 19.5L8.25 12l7.5-7.5" />
    </Svg>
  )
}

export function ChevronRight(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class} aria-hidden={props['aria-hidden']}>
      <path stroke-linecap="round" stroke-linejoin="round" d="M8.25 4.5l7.5 7.5-7.5 7.5" />
    </Svg>
  )
}

export function ChatBubble(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class} aria-hidden={props['aria-hidden']}>
      <path
        stroke-linecap="round"
        stroke-linejoin="round"
        d="M2.25 12.76c0 1.6 1.123 2.994 2.707 3.227 1.087.16 2.185.283 3.293.369V21l4.076-4.076a1.526 1.526 0 011.037-.443 48.282 48.282 0 005.68-.494c1.584-.233 2.707-1.626 2.707-3.228V6.741c0-1.602-1.123-2.995-2.707-3.228A48.394 48.394 0 0012 3c-2.392 0-4.744.175-7.043.513C3.373 3.746 2.25 5.14 2.25 6.741v6.018z"
      />
    </Svg>
  )
}

export function Language(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class} aria-hidden={props['aria-hidden']}>
      <path
        stroke-linecap="round"
        stroke-linejoin="round"
        d="M10.5 21l5.25-11.25L21 21m-9-3h7.5M3 5.621a48.474 48.474 0 016-.371m0 0c1.12 0 2.233.038 3.334.114M9 5.25V3m3.334 2.364C11.176 10.658 7.69 15.08 3 17.502m9.334-12.138c.896.061 1.785.147 2.666.257m-4.589 8.495a18.023 18.023 0 01-3.827-5.802"
      />
    </Svg>
  )
}

export function XMark(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class} aria-hidden={props['aria-hidden']}>
      <path stroke-linecap="round" stroke-linejoin="round" d="M6 18L18 6M6 6l12 12" />
    </Svg>
  )
}

export function BarsBottomLeft(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class} aria-hidden={props['aria-hidden']}>
      <path
        stroke-linecap="round"
        stroke-linejoin="round"
        d="M3.75 6.75h16.5M3.75 12h16.5m-16.5 5.25H12"
      />
    </Svg>
  )
}

/**
 * Lucide `panel-left`: a window with the leading column marked.
 *
 * Drawn at stroke 2, unlike the rest of the set: it sits alone in the window
 * strip beside the macOS window buttons, and at 1.5 it reads thinner than they
 * do.
 */
export function PanelLeft(props: IconProps) {
  return (
    <Svg
      size={props.size}
      class={props.class}
      strokeWidth={props.strokeWidth ?? 2}
      aria-hidden={props['aria-hidden']}
    >
      <rect width="18" height="18" x="3" y="3" rx="2" />
      <path stroke-linecap="round" stroke-linejoin="round" d="M9 3v18" />
    </Svg>
  )
}

export function CommandLine(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class} aria-hidden={props['aria-hidden']}>
      <path
        stroke-linecap="round"
        stroke-linejoin="round"
        d="M6.75 7.5l3 2.25-3 2.25m4.5 0h3m-9 8.25h13.5A2.25 2.25 0 0021 18V6a2.25 2.25 0 00-2.25-2.25H5.25A2.25 2.25 0 003 6v12a2.25 2.25 0 002.25 2.25z"
      />
    </Svg>
  )
}

export function Document(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class} aria-hidden={props['aria-hidden']}>
      <path
        stroke-linecap="round"
        stroke-linejoin="round"
        d="M19.5 14.25v-2.625a3.375 3.375 0 00-3.375-3.375h-1.5A1.125 1.125 0 0113.5 7.125v-1.5a3.375 3.375 0 00-3.375-3.375H8.25m2.25 0H5.625c-.621 0-1.125.504-1.125 1.125v17.25c0 .621.504 1.125 1.125 1.125h12.75c.621 0 1.125-.504 1.125-1.125V11.25a9 9 0 00-9-9z"
      />
    </Svg>
  )
}

export function DocumentText(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class} aria-hidden={props['aria-hidden']}>
      <path
        stroke-linecap="round"
        stroke-linejoin="round"
        d="M19.5 14.25v-2.625a3.375 3.375 0 00-3.375-3.375h-1.5A1.125 1.125 0 0113.5 7.125v-1.5a3.375 3.375 0 00-3.375-3.375H8.25m0 12.75h7.5m-7.5 3H12M10.5 2.25H5.625c-.621 0-1.125.504-1.125 1.125v17.25c0 .621.504 1.125 1.125 1.125h12.75c.621 0 1.125-.504 1.125-1.125V11.25a9 9 0 00-9-9z"
      />
    </Svg>
  )
}

export function PaperClip(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class} aria-hidden={props['aria-hidden']}>
      <path
        stroke-linecap="round"
        stroke-linejoin="round"
        d="M18.375 12.739l-7.693 7.693a4.5 4.5 0 01-6.364-6.364l10.94-10.94A3 3 0 1119.5 7.372L8.552 18.32m.009-.01l-.01.01m5.699-9.941l-7.81 7.81a1.5 1.5 0 002.112 2.13"
      />
    </Svg>
  )
}

export function CheckCircle(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class} aria-hidden={props['aria-hidden']}>
      <path
        stroke-linecap="round"
        stroke-linejoin="round"
        d="M9 12.75L11.25 15 15 9.75M21 12a9 9 0 11-18 0 9 9 0 0118 0z"
      />
    </Svg>
  )
}

export function Clipboard(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class} aria-hidden={props['aria-hidden']}>
      <path
        stroke-linecap="round"
        stroke-linejoin="round"
        d="M15.666 3.888A2.25 2.25 0 0013.5 2.25h-3c-1.03 0-1.9.693-2.166 1.638m7.332 0c.055.194.084.4.084.612v0a.75.75 0 01-.75.75H9a.75.75 0 01-.75-.75v0c0-.212.03-.418.084-.612m7.332 0c.646.049 1.288.11 1.927.184 1.1.128 1.907 1.077 1.907 2.185V19.5a2.25 2.25 0 01-2.25 2.25H6.75A2.25 2.25 0 014.5 19.5V6.257c0-1.108.806-2.057 1.907-2.185a48.208 48.208 0 011.927-.184"
      />
    </Svg>
  )
}

export function Check(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class} aria-hidden={props['aria-hidden']}>
      <path stroke-linecap="round" stroke-linejoin="round" d="M4.5 12.75l6 6 9-13.5" />
    </Svg>
  )
}

export function PencilSquare(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class} aria-hidden={props['aria-hidden']}>
      <path
        stroke-linecap="round"
        stroke-linejoin="round"
        d="M16.862 4.487l1.687-1.688a1.875 1.875 0 112.652 2.652L10.582 16.07a4.5 4.5 0 01-1.897 1.13L6 18l.8-2.685a4.5 4.5 0 011.13-1.897l8.932-8.931zm0 0L19.5 7.125M18 14v4.75A2.25 2.25 0 0115.75 21H5.25A2.25 2.25 0 013 18.75V8.25A2.25 2.25 0 015.25 6H10"
      />
    </Svg>
  )
}

export function Squares(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class} aria-hidden={props['aria-hidden']}>
      <path
        stroke-linecap="round"
        stroke-linejoin="round"
        d="M3.75 6A2.25 2.25 0 016 3.75h2.25A2.25 2.25 0 0110.5 6v2.25a2.25 2.25 0 01-2.25 2.25H6a2.25 2.25 0 01-2.25-2.25V6zM3.75 15.75A2.25 2.25 0 016 13.5h2.25a2.25 2.25 0 012.25 2.25V18a2.25 2.25 0 01-2.25 2.25H6A2.25 2.25 0 013.75 18v-2.25zM13.5 6a2.25 2.25 0 012.25-2.25H18A2.25 2.25 0 0120.25 6v2.25A2.25 2.25 0 0118 10.5h-2.25a2.25 2.25 0 01-2.25-2.25V6zM13.5 15.75a2.25 2.25 0 012.25-2.25H18a2.25 2.25 0 012.25 2.25V18A2.25 2.25 0 0118 20.25h-2.25A2.25 2.25 0 0113.5 18v-2.25z"
      />
    </Svg>
  )
}

export function Cog(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class} aria-hidden={props['aria-hidden']}>
      <path
        stroke-linecap="round"
        stroke-linejoin="round"
        d="M9.594 3.94c.09-.542.56-.94 1.11-.94h2.593c.55 0 1.02.398 1.11.94l.213 1.281c.063.374.313.686.645.87.074.04.147.083.22.127.324.196.72.257 1.075.124l1.217-.456a1.125 1.125 0 011.37.49l1.296 2.247a1.125 1.125 0 01-.26 1.431l-1.003.827c-.293.24-.438.613-.431.992a6.759 6.759 0 010 .255c-.007.378.138.75.43.99l1.005.828c.424.35.534.954.26 1.43l-1.298 2.247a1.125 1.125 0 01-1.369.491l-1.217-.456c-.355-.133-.75-.072-1.076.124a6.57 6.57 0 01-.22.128c-.331.183-.581.495-.644.869l-.213 1.28c-.09.543-.56.941-1.11.941h-2.594c-.55 0-1.02-.398-1.11-.94l-.213-1.281c-.062-.374-.312-.686-.644-.87a6.52 6.52 0 01-.22-.127c-.325-.196-.72-.257-1.076-.124l-1.217.456a1.125 1.125 0 01-1.369-.49l-1.297-2.247a1.125 1.125 0 01.26-1.431l1.004-.827c.292-.24.437-.613.43-.992a6.932 6.932 0 010-.255c.007-.378-.138-.75-.43-.99l-1.004-.828a1.125 1.125 0 01-.26-1.43l1.297-2.247a1.125 1.125 0 011.37-.491l1.216.456c.356.133.751.072 1.076-.124.072-.044.146-.087.22-.128.332-.183.582-.495.644-.869l.214-1.281z"
      />
      <path stroke-linecap="round" stroke-linejoin="round" d="M15 12a3 3 0 11-6 0 3 3 0 016 0z" />
    </Svg>
  )
}

export function EllipsisHorizontal(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class} aria-hidden={props['aria-hidden']}>
      <path
        stroke-linecap="round"
        stroke-linejoin="round"
        d="M6.75 12a.75.75 0 1 1-1.5 0 .75.75 0 0 1 1.5 0ZM12.75 12a.75.75 0 1 1-1.5 0 .75.75 0 0 1 1.5 0ZM18.75 12a.75.75 0 1 1-1.5 0 .75.75 0 0 1 1.5 0Z"
      />
    </Svg>
  )
}

export function CodeBracket(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class} aria-hidden={props['aria-hidden']}>
      <path
        stroke-linecap="round"
        stroke-linejoin="round"
        d="M17.25 6.75 22.5 12l-5.25 5.25m-10.5 0L1.5 12l5.25-5.25m7.5-3-4.5 16.5"
      />
    </Svg>
  )
}

export function Eye(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class} aria-hidden={props['aria-hidden']}>
      <path
        stroke-linecap="round"
        stroke-linejoin="round"
        d="M2.036 12.322a1.012 1.012 0 0 1 0-.639C3.423 7.51 7.36 4.5 12 4.5c4.638 0 8.573 3.007 9.963 7.178.07.207.07.431 0 .639C20.577 16.49 16.64 19.5 12 19.5c-4.638 0-8.573-3.007-9.963-7.178Z"
      />
      <path
        stroke-linecap="round"
        stroke-linejoin="round"
        d="M15 12a3 3 0 1 1-6 0 3 3 0 0 1 6 0Z"
      />
    </Svg>
  )
}

export function BookOpen(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class} aria-hidden={props['aria-hidden']}>
      <path
        stroke-linecap="round"
        stroke-linejoin="round"
        d="M12 6.042A8.967 8.967 0 006 3.75c-1.052 0-2.062.18-3 .512v14.25A8.987 8.987 0 016 18c2.305 0 4.408.867 6 2.292m0-14.25a8.966 8.966 0 016-2.292c1.052 0 2.062.18 3 .512v14.25A8.987 8.987 0 0018 18a8.967 8.967 0 00-6 2.292m0-14.25v14.25"
      />
    </Svg>
  )
}

/** A branch: two commits on one line and a third forked off it. */
export function GitBranch(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class} aria-hidden={props['aria-hidden']}>
      <circle cx="6" cy="5" r="2" />
      <circle cx="6" cy="19" r="2" />
      <circle cx="18" cy="7" r="2" />
      <path stroke-linecap="round" stroke-linejoin="round" d="M6 7v10M18 9c0 5-12 3-12 8" />
    </Svg>
  )
}

export function GitPullRequest(props: IconProps) {
  return (
    <Svg size={props.size} class={props.class} aria-hidden={props['aria-hidden']}>
      <circle cx="6" cy="5" r="2" />
      <circle cx="6" cy="19" r="2" />
      <circle cx="18" cy="19" r="2" />
      <path
        stroke-linecap="round"
        stroke-linejoin="round"
        d="M6 7v10M18 17V9a3 3 0 0 0-3-3h-4m2-2-2 2 2 2"
      />
    </Svg>
  )
}

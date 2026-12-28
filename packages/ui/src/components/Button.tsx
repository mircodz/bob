import React from "react";

export interface ButtonProps extends React.ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: "primary" | "secondary" | "danger" | "ghost";
  compact?: boolean;
  busy?: boolean;
}

export const Button = React.forwardRef<HTMLButtonElement, ButtonProps>(function Button(
  { variant = "secondary", compact, busy, disabled, type = "button", className = "", ...props },
  ref
) {
  return (
    <button
      {...props}
      ref={ref}
      type={type}
      disabled={disabled || busy}
      aria-busy={busy || props["aria-busy"]}
      className={`ui-button btn-${variant}${compact ? " ui-button-compact" : ""} ${className}`.trim()}
    />
  );
});

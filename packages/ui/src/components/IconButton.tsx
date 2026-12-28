import React from "react";
import { Button, type ButtonProps } from "./Button";

export interface IconButtonProps extends Omit<ButtonProps, "aria-label"> {
  label: string;
  children: React.ReactElement;
}

export const IconButton = React.forwardRef<HTMLButtonElement, IconButtonProps>(function IconButton(
  { label, title = label, variant = "ghost", compact = true, className = "", ...props },
  ref
) {
  return (
    <Button
      {...props}
      ref={ref}
      variant={variant}
      compact={compact}
      aria-label={label}
      title={title}
      className={`ui-icon-button ${className}`.trim()}
    />
  );
});

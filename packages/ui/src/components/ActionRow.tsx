import React from "react";

export interface ActionRowProps extends React.HTMLAttributes<HTMLDivElement> {
  field?: React.ReactElement;
}

export const ActionRow: React.FC<ActionRowProps> = ({
  field,
  children,
  className = "",
  ...props
}) => (
  <div {...props} className={`action-row ${className}`.trim()}>
    <div className={field ? "action-grid with-field" : "action-grid"}>
      {field}
      {children}
    </div>
  </div>
);

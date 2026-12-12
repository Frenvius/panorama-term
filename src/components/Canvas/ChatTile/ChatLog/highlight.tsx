import React from 'react';

import styles from './LogRow/styles.module.scss';

const splitHighlight = (text: string, query: string, active: boolean): React.ReactNode[] => {
  const lower = text.toLowerCase();
  const needle = query.toLowerCase();
  const parts: React.ReactNode[] = [];
  let pos = 0;
  let at = lower.indexOf(needle);
  let key = 0;
  while (at !== -1) {
    if (at > pos) parts.push(text.slice(pos, at));
    parts.push(
      <mark key={key++} className={active ? styles.findHitActive : styles.findHit}>
        {text.slice(at, at + needle.length)}
      </mark>
    );
    pos = at + needle.length;
    at = lower.indexOf(needle, pos);
  }
  if (pos < text.length) parts.push(text.slice(pos));
  return parts;
};

export const highlightText = (text: string, query: string | undefined, active = false): React.ReactNode =>
  query && query.length > 0 ? splitHighlight(text, query, active) : text;

const highlightChildren = (children: React.ReactNode, query: string, active: boolean): React.ReactNode => {
  if (typeof children === 'string') return splitHighlight(children, query, active);
  if (Array.isArray(children))
    return children.map((child, index) => <React.Fragment key={index}>{highlightChildren(child, query, active)}</React.Fragment>);
  if (React.isValidElement(children)) {
    const nodeChildren = (children.props as { children?: React.ReactNode }).children;
    if (nodeChildren == null) return children;
    return React.cloneElement(children, undefined, highlightChildren(nodeChildren, query, active));
  }
  return children;
};

export const highlightNodes = (nodes: React.ReactNode, query: string | undefined, active = false): React.ReactNode =>
  query && query.length > 0 ? highlightChildren(nodes, query, active) : nodes;

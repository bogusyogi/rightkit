// Calendar's contextual sidebar: Create + a mini-month date picker + a "My
// calendars" toggle list. Mirrors calendar.google.com's left rail. The mini
// month drives the main grid's date cursor; the toggles drive which calendars
// overlay via the shared host state.
import { Button, IconButton, NavList, type NavGroup } from "@rightkit/react-shell/react";
import { Icon } from "../../icons.js";
import { useCalendarNavModel, useMiniMonthModel } from "../../models/calendarNav.js";
import { useViewLabels } from "../viewLabels.js";

function MiniMonth() {
  const month = useMiniMonthModel({ labels: useViewLabels() });

  return (
    <div className="mini-month">
      <div className="mini-head">
        <span className="mini-label">{month.title}</span>
        <div className="mini-nav">
          <IconButton label="Previous month" className="mini-arrow" title="Previous month" onClick={month.previousMonth}>
            <Icon name="chevron-left" size={15} />
          </IconButton>
          <IconButton label="Next month" className="mini-arrow" title="Next month" onClick={month.nextMonth}>
            <Icon name="chevron-right" size={15} />
          </IconButton>
        </div>
      </div>
      <div className="mini-dow">
        {month.weekdays.map((w, i) => <span key={i}>{w}</span>)}
      </div>
      <div className="mini-grid">
        {month.cells.map((cell, i) => {
          const cls = [
            "mini-day",
            cell.inMonth ? "" : "out",
            cell.isToday ? "today" : "",
            cell.selected ? "sel" : "",
          ].filter(Boolean).join(" ");
          return (
            <Button variant="ghost" key={i} className={cls} onClick={cell.select}>
              {cell.day}
            </Button>
          );
        })}
      </div>
    </div>
  );
}

export function CalendarNav() {
  const nav = useCalendarNavModel({ labels: useViewLabels() });

  const calendarGroups: NavGroup[] = [
    {
      items: [
        {
          ...nav.all,
          icon: <span className="cal-swatch cal-swatch-all" />,
        },
        ...nav.calendars.map((c) => ({
          id: c.id,
          label: c.label,
          ariaLabel: c.ariaLabel,
          icon: <span className="cal-swatch" style={{ background: c.color || "var(--copper)" }} />,
        })),
      ],
    },
  ];

  return (
    <div className="appnav">
      <Button variant="primary" className="nav-new" title="Create event" onClick={nav.createEvent}>
        <Icon name="plus" size={20} />
        <span>Create</span>
      </Button>

      <MiniMonth />

      <div className="labels-head"><span>My calendars</span></div>
      {nav.calendars.length === 0 ? (
        <p className="hint nav-hint">No calendars yet.</p>
      ) : (
        <NavList
          label="My calendars"
          groups={calendarGroups}
          activeId={nav.activeId}
          onNavigate={nav.navigate}
          itemCheck={(item) => {
            const c = nav.calendars.find((x) => x.id === item.id);
            if (!c) return undefined;
            return { checked: c.checked, onChange: c.toggle };
          }}
        />
      )}
    </div>
  );
}

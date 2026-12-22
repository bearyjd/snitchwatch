import QtQuick

QtObject {
    readonly property double dayMs: 86400000
    readonly property double minuteMs: 60000

    function minute(text) {
        const parts = /^(\d{2}):(\d{2})$/.exec(text.trim());
        if (!parts)
            return -1;
        const hour = Number(parts[1]);
        const mins = Number(parts[2]);
        return hour < 24 && mins < 60 ? hour * 60 + mins : -1;
    }

    // Represent civil dates on a UTC calendar until an offset is known.
    // On a fold two candidate offsets can be valid. In a gap none are.
    function boundary(day, minute, utc) {
        const civil = day + minute * minuteMs;
        if (utc)
            return civil;
        const offsets = new Set([
            new Date(civil - 2 * dayMs).getTimezoneOffset(),
            new Date(civil).getTimezoneOffset(),
            new Date(civil + 2 * dayMs).getTimezoneOffset()
        ]);
        const matches = Array.from(offsets).filter(offset => {
            const candidate = civil + offset * minuteMs;
            return new Date(candidate).getTimezoneOffset() === offset;
        });
        return matches.length === 1 ? civil + matches[0] * minuteMs : null;
    }

    function forecast(now, weekday, startText, endText, utc) {
        const startMinute = minute(startText);
        const endMinute = minute(endText);
        if (!Number.isInteger(weekday) || weekday < 0 || weekday > 6
            || startMinute < 0 || endMinute < 0 || startMinute === endMinute)
            return null;
        const today = new Date(now);
        const civilToday = utc
            ? Date.UTC(today.getUTCFullYear(), today.getUTCMonth(), today.getUTCDate())
            : Date.UTC(today.getFullYear(), today.getMonth(), today.getDate());
        let inWindow = false;
        let skipped = 0;
        const transitions = [];
        for (let delta = -1; delta <= 15; delta++) {
            const day = civilToday + delta * dayMs;
            if (new Date(day).getUTCDay() !== weekday)
                continue;
            const endDay = endMinute < startMinute ? day + dayMs : day;
            const start = boundary(day, startMinute, utc);
            const end = boundary(endDay, endMinute, utc);
            if (start === null || end === null || end <= start) {
                if (delta >= 0 || endDay === civilToday)
                    skipped++;
                continue;
            }
            if (start <= now && now < end)
                inWindow = true;
            if (start > now)
                transitions.push({atMs: start, starts: true});
            if (end > now)
                transitions.push({atMs: end, starts: false});
        }
        return {inWindow: inWindow, skipped: skipped, transitions: transitions.slice(0, 2)};
    }
}

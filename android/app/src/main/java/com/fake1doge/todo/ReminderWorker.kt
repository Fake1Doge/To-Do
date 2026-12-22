package com.fake1doge.todo

import android.content.Context
import androidx.work.Worker
import androidx.work.WorkerParameters
import org.json.JSONObject
import java.time.LocalDate
import java.time.format.DateTimeFormatter
import java.time.temporal.ChronoUnit
import java.util.Locale

class ReminderWorker(
    appContext: Context,
    params: WorkerParameters
) : Worker(appContext, params) {

    override fun doWork(): Result {
        if (!NotificationHelper.hasPermission(applicationContext)) {
            return Result.success()
        }

        val prefs = applicationContext.getSharedPreferences(
            NotificationHelper.PREFS_NAME,
            Context.MODE_PRIVATE
        )
        val rawJson = prefs.getString(NotificationHelper.KEY_TODOS_JSON, null)
            ?: return Result.success()

        val today = LocalDate.now()
        val todayStr = today.toString()
        val shortFmt = DateTimeFormatter.ofPattern("MMM d", Locale.ENGLISH)

        val cachedDay = prefs.getString(NotificationHelper.KEY_NOTIFIED_DAY, "")
        val notifiedSet = if (cachedDay == todayStr) {
            prefs.getStringSet(NotificationHelper.KEY_NOTIFIED_KEYS, emptySet())
                ?.toMutableSet() ?: mutableSetOf()
        } else {
            mutableSetOf()
        }

        var changed = false
        try {
            val root = JSONObject(rawJson)
            val items = root.optJSONArray("items") ?: return Result.success()

            for (i in 0 until items.length()) {
                val obj = items.optJSONObject(i) ?: continue
                if (obj.optBoolean("deleted", false) || obj.optBoolean("completed", false)) {
                    continue
                }
                val dueStr = obj.optString("due_date", "").trim()
                if (dueStr.isEmpty() || dueStr == "null") continue

                val dueDate = runCatching { LocalDate.parse(dueStr) }.getOrNull() ?: continue
                val daysLeft = ChronoUnit.DAYS.between(today, dueDate)

                val prio = obj.optString("priority", "").takeIf { it.isNotEmpty() && it != "null" }
                val leadDays = when (prio) {
                    "High" -> 7L
                    "Medium" -> 5L
                    "Low" -> 3L
                    else -> 1L
                }
                if (daysLeft > leadDays) continue

                val id = obj.optString("id", "task-$i")
                val dedupKey = "$id:$dueStr:${prio ?: "None"}"
                if (notifiedSet.contains(dedupKey)) continue

                val title = obj.optString("title", "To-Do").ifBlank { "To-Do" }
                val details = obj.optString("details", "").trim()
                val whenLabel = when {
                    daysLeft < 0 -> "Overdue ${-daysLeft}d"
                    daysLeft == 0L -> "Due today"
                    daysLeft == 1L -> "Tomorrow"
                    else -> "In ${daysLeft}d"
                }
                val shortDate = dueDate.format(shortFmt)
                val prioShort = when (prio) {
                    "High" -> "High"
                    "Medium" -> "Med"
                    "Low" -> "Low"
                    else -> null
                }
                val summary = if (prioShort != null) {
                    "$whenLabel · $shortDate · $prioShort"
                } else {
                    "$whenLabel · $shortDate"
                }
                val body = if (details.isEmpty()) {
                    summary
                } else {
                    "$summary\n${details.take(100)}"
                }

                if (NotificationHelper.showNotification(applicationContext, "todo-$id", title, body)) {
                    notifiedSet.add(dedupKey)
                    changed = true
                }
            }
        } catch (_: Exception) {
            return Result.success()
        }

        if (changed) {
            prefs.edit()
                .putString(NotificationHelper.KEY_NOTIFIED_DAY, todayStr)
                .putStringSet(NotificationHelper.KEY_NOTIFIED_KEYS, notifiedSet)
                .apply()
        }

        return Result.success()
    }
}

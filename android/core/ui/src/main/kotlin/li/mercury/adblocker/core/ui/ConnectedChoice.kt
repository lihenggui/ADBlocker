/*
 * Copyright (C) 2026 Mercury Li
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License version 3 as
 * published by the Free Software Foundation.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License
 * along with this program. If not, see <https://www.gnu.org/licenses/>.
 */

package li.mercury.adblocker.core.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.text.TextAutoSize
import androidx.compose.material3.ButtonGroupDefaults
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.Icon
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.ToggleButton
import androidx.compose.material3.ToggleButtonDefaults
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.hideFromAccessibility
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.isSpecified
import androidx.compose.ui.unit.sp
import li.mercury.adblocker.core.designsystem.icon.AdbIcons

// Tighter horizontal chrome than ToggleButtonDefaults so 3-way choices stay
// readable on compact 360dp phones without clipping labels like "System".
private val CompactContentPadding = PaddingValues(horizontal = 8.dp, vertical = 8.dp)
private val CheckIconSize = 16.dp
private val CheckIconSpacing = 4.dp
private val MinLabelFontSize = 11.sp

/**
 * One of a few exclusive options, as a connected button group: the
 * replacement for the segmented button (M3 button groups). The group spans
 * the width it is given, up to a maximum on wide windows; the selected
 * button turns fully round and shows a check, so that the choice is shown by
 * more than color.
 *
 * Inside a list item ([inListItem]), whose container is the buttons' own
 * surface container, the unselected buttons take the highest container so
 * that their shapes stay visible.
 */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun <T> ConnectedChoice(
    options: List<T>,
    selected: T,
    onSelect: (T) -> Unit,
    label: @Composable (T) -> String,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    inListItem: Boolean = false,
    optionContentDescription: (@Composable (T) -> String?)? = null,
) {
    // The maximum first: after fillMaxWidth, the width is fixed and a maximum no longer applies.
    val colors = if (inListItem) {
        ToggleButtonDefaults.colors(containerColor = MaterialTheme.colorScheme.surfaceContainerHighest)
    } else {
        ToggleButtonDefaults.colors()
    }
    Row(
        modifier
            .widthIn(max = 480.dp)
            .fillMaxWidth()
            .height(IntrinsicSize.Min)
            .selectableGroup(),
        horizontalArrangement = Arrangement.spacedBy(ButtonGroupDefaults.ConnectedSpaceBetween),
    ) {
        options.forEachIndexed { index, option ->
            val checked = option == selected
            val accessibleName = optionContentDescription?.invoke(option)
            ToggleButton(
                checked = checked,
                onCheckedChange = { if (it) onSelect(option) },
                enabled = enabled,
                colors = colors,
                contentPadding = CompactContentPadding,
                modifier = Modifier
                    .weight(1f)
                    .fillMaxHeight()
                    .semantics {
                        role = Role.RadioButton
                        if (accessibleName != null) {
                            contentDescription = accessibleName
                        }
                    },
                shapes = when (index) {
                    0 -> ButtonGroupDefaults.connectedLeadingButtonShapes()
                    options.lastIndex -> ButtonGroupDefaults.connectedTrailingButtonShapes()
                    else -> ButtonGroupDefaults.connectedMiddleButtonShapes()
                },
            ) {
                if (checked) {
                    Icon(AdbIcons.Check, contentDescription = null, modifier = Modifier.size(CheckIconSize))
                    Spacer(Modifier.size(CheckIconSpacing))
                }
                val maxFontSize = LocalTextStyle.current.fontSize.takeIf { it.isSpecified } ?: 14.sp
                Text(
                    text = label(option),
                    maxLines = 3,
                    textAlign = TextAlign.Center,
                    overflow = TextOverflow.Ellipsis,
                    autoSize = TextAutoSize.StepBased(
                        minFontSize = if (MinLabelFontSize < maxFontSize) MinLabelFontSize else maxFontSize,
                        maxFontSize = maxFontSize,
                    ),
                    modifier = if (accessibleName != null) {
                        // Avoid reading both the short visual tag and the full accessible name.
                        Modifier.semantics { hideFromAccessibility() }
                    } else {
                        Modifier
                    },
                )
            }
        }
    }
}

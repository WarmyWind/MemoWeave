package memoweave.ui.theme

import org.junit.Assert.assertTrue
import org.junit.Test

class ThemeContrastTest {
    @Test
    fun enforcesStrictWcagContrastForLightAndDarkEmeraldPalettes() {
        // Light mode primary CTA (#FFFFFF on #0F766E) >= 5.0:1
        val lightPrimaryCr = ThemeContrast.contrastRatio(LightMemoWeavePalette.onBrand, LightMemoWeavePalette.brand)
        assertTrue("Light CTA CR must be >= 5.0, was $lightPrimaryCr", lightPrimaryCr >= 5.0)

        // Dark mode primary CTA (#042F2E on #14B8A6) >= 5.0:1 (fixes GTUI-R16-11 2.77:1 regression!)
        val darkPrimaryCr = ThemeContrast.contrastRatio(DarkMemoWeavePalette.onBrand, DarkMemoWeavePalette.brand)
        assertTrue("Dark CTA CR must be >= 5.0, was $darkPrimaryCr", darkPrimaryCr >= 5.0)

        // Dark mode brand text/links on dark surface >= 5.0:1
        val darkBrandOnSurface = ThemeContrast.contrastRatio(DarkMemoWeavePalette.brand, DarkMemoWeavePalette.surface)
        assertTrue("Dark brand on surface CR must be >= 5.0, was $darkBrandOnSurface", darkBrandOnSurface >= 5.0)

        // Dark mode disabled controls (`停止收音`, etc.) >= 4.5:1 (fixes GTUI-R16-11 2.07:1!)
        val darkDisabledCr = ThemeContrast.contrastRatio(DarkMemoWeavePalette.disabledContent, DarkMemoWeavePalette.disabledContainer)
        assertTrue("Dark disabled CTA CR must be >= 4.5, was $darkDisabledCr", darkDisabledCr >= 4.5)

        // Dark mode CalendarDialog future dates >= 5.2:1 (fixes GTUI-R16-11 1.64:1!)
        val darkFutureDateCr = ThemeContrast.contrastRatio(DarkMemoWeavePalette.futureDateText, DarkMemoWeavePalette.surface)
        assertTrue("Dark calendar future date CR must be >= 5.2, was $darkFutureDateCr", darkFutureDateCr >= 5.2)

        // Light mode disabled & future dates >= 4.5:1
        val lightDisabledCr = ThemeContrast.contrastRatio(LightMemoWeavePalette.disabledContent, LightMemoWeavePalette.disabledContainer)
        assertTrue("Light disabled CTA CR must be >= 4.5, was $lightDisabledCr", lightDisabledCr >= 4.5)
        val lightFutureDateCr = ThemeContrast.contrastRatio(LightMemoWeavePalette.futureDateText, LightMemoWeavePalette.surface)
        assertTrue("Light calendar future date CR must be >= 4.5, was $lightFutureDateCr", lightFutureDateCr >= 4.5)

        // Dark mode user chat bubble >= 4.5:1
        val darkBubbleCr = ThemeContrast.contrastRatio(DarkMemoWeavePalette.onUserBubble, DarkMemoWeavePalette.userBubble)
        assertTrue("Dark user bubble CR must be >= 4.5, was $darkBubbleCr", darkBubbleCr >= 4.5)

        // Precision Aero Weave Teal contrast checks (Light surface & Dark Obsidian surface)
        val lightWeaveCr = ThemeContrast.contrastRatio(LightMemoWeavePalette.weave, LightMemoWeavePalette.surface)
        assertTrue("Light weave accent CR on surface must be >= 3.5, was $lightWeaveCr", lightWeaveCr >= 3.5)
        val darkWeaveCr = ThemeContrast.contrastRatio(DarkMemoWeavePalette.weave, DarkMemoWeavePalette.surface)
        assertTrue("Dark weave accent CR on obsidian surface must be >= 8.0, was $darkWeaveCr", darkWeaveCr >= 8.0)

        // Semantic calm amber, green, brand, and secondary text pairs in both Light Pearl & Dark Obsidian (>= 4.5:1 AA)
        for ((name, palette) in listOf("Light" to LightMemoWeavePalette, "Dark" to DarkMemoWeavePalette)) {
            val primaryTextCr = ThemeContrast.contrastRatio(palette.textPrimary, palette.surface)
            assertTrue("$name textPrimary on surface >= 7.0, was $primaryTextCr", primaryTextCr >= 7.0)

            val secondaryTextCr = ThemeContrast.contrastRatio(palette.textSecondary, palette.surface)
            assertTrue("$name textSecondary on surface >= 4.5, was $secondaryTextCr", secondaryTextCr >= 4.5)

            val amberBannerCr = ThemeContrast.contrastRatio(palette.amberText, palette.amberSurface)
            assertTrue("$name amberText on amberSurface >= 4.5, was $amberBannerCr", amberBannerCr >= 4.5)

            val greenBadgeCr = ThemeContrast.contrastRatio(palette.green, palette.greenSurface)
            assertTrue("$name green on greenSurface >= 4.5, was $greenBadgeCr", greenBadgeCr >= 4.5)

            val brandChipCr = ThemeContrast.contrastRatio(palette.brandDark, palette.brandSoft)
            assertTrue("$name brandDark on brandSoft >= 4.5, was $brandChipCr", brandChipCr >= 4.5)

            val indigoChipCr = ThemeContrast.contrastRatio(palette.indigo, palette.indigoSoft)
            assertTrue("$name indigo on indigoSoft >= 4.5, was $indigoChipCr", indigoChipCr >= 4.5)

            val violetChipCr = ThemeContrast.contrastRatio(palette.violet, palette.violetSoft)
            assertTrue("$name violet on violetSoft >= 4.5, was $violetChipCr", violetChipCr >= 4.5)

            val cyanChipCr = ThemeContrast.contrastRatio(palette.cyan, palette.cyanSoft)
            assertTrue("$name cyan on cyanSoft >= 4.5, was $cyanChipCr", cyanChipCr >= 4.5)
        }
    }
}
